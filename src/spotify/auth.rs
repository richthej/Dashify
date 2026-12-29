//! Sign-in with Spotify's Authorization Code + PKCE flow. The password is only ever typed on
//! Spotify's own page; this app holds revocable tokens, encrypted for the current Windows user.
use super::api::{ApiError, Http, enc};
use crate::prelude::*;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::*;

/// Registered in the user's Spotify app. Spotify accepts any port on this loopback path for PKCE.
pub const REDIRECT: &str = "http://127.0.0.1:8898/callback";
const PORT: u16 = 8898;
const SCOPES: &str = "user-library-read user-library-modify playlist-read-private playlist-read-collaborative \
user-follow-read user-follow-modify user-top-read user-read-recently-played user-read-playback-state \
user-modify-playback-state user-read-currently-playing playlist-modify-public playlist-modify-private";

#[derive(Clone, Default)]
pub struct Tokens {
    pub client_id: String,
    pub access: String,
    pub refresh: String,
    /// Unix seconds
    pub expires: u64,
    /// What Spotify allowed, separated by spaces. Empty for a sign-in saved before this was kept.
    pub scope: String,
}
impl Tokens {
    pub fn edits_lists(&self) -> bool {
        ["playlist-modify-public", "playlist-modify-private"].iter().all(|s| self.scope.split(' ').any(|x| x == *s))
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn valid_client_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn b64url(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut o = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..=c.len() {
            o.push(A[(n >> (18 - 6 * i)) as usize & 63] as char);
        }
    }
    o
}

fn random(n: usize) -> String {
    let mut b = vec![0u8; n];
    let st = unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    assert!(st.is_ok(), "system random generator failed");
    b64url(&b)
}

fn sha256(d: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    let st = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, d, &mut out) };
    assert!(st.is_ok(), "SHA-256 failed");
    out
}

fn store() -> PathBuf {
    crate::config::dir().join("session.bin")
}

fn dpapi(data: &[u8], seal: bool) -> Result<Vec<u8>> {
    unsafe {
        let i = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut o = CRYPT_INTEGER_BLOB::default();
        if seal {
            CryptProtectData(&i, w!("Dashify"), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut o)?;
        } else {
            CryptUnprotectData(&i, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut o)?;
        }
        let v = std::slice::from_raw_parts(o.pbData, o.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(o.pbData as _)));
        Ok(v)
    }
}

/// Writes a secret that only this Windows account can read back.
pub fn seal(at: PathBuf, secret: &str) {
    if let Ok(b) = dpapi(secret.as_bytes(), true) {
        let tmp = at.with_extension("tmp");
        if std::fs::write(&tmp, b).is_ok() {
            let _ = std::fs::rename(tmp, at);
        }
    }
}
pub fn unseal(at: PathBuf) -> Option<String> {
    String::from_utf8(dpapi(&std::fs::read(at).ok()?, false).ok()?).ok()
}

pub fn save(t: &Tokens) {
    seal(store(), &json!({ "client_id": t.client_id, "access": t.access, "refresh": t.refresh, "expires": t.expires, "scope": t.scope }).to_string());
}
pub fn load() -> Option<Tokens> {
    let v: Value = serde_json::from_str(&unseal(store())?).ok()?;
    let s = |k: &str| v[k].as_str().map(str::to_string);
    Some(Tokens { client_id: s("client_id")?, access: s("access")?, refresh: s("refresh")?, expires: v["expires"].as_u64()?, scope: s("scope").unwrap_or_default() })
}
pub fn forget() {
    let _ = std::fs::remove_file(store());
}

fn take(v: &Value, client_id: &str, old: Option<&Tokens>) -> std::result::Result<Tokens, ApiError> {
    let access = v["access_token"].as_str().ok_or(ApiError::Other("Spotify sent no access token".into()))?;
    Ok(Tokens {
        client_id: client_id.into(),
        access: access.into(),
        // Refresh tokens rotate only sometimes; keep the old one when no new one arrives.
        refresh: v["refresh_token"].as_str().or(old.map(|t| t.refresh.as_str())).unwrap_or("").into(),
        expires: now() + v["expires_in"].as_u64().unwrap_or(3600),
        scope: v["scope"].as_str().or(old.map(|t| t.scope.as_str())).unwrap_or("").into(),
    })
}

pub fn refresh(http: &Http, t: &Tokens) -> std::result::Result<Tokens, ApiError> {
    let v = http.token(&[("grant_type", "refresh_token"), ("refresh_token", &t.refresh), ("client_id", &t.client_id)])?;
    take(&v, &t.client_id, Some(t))
}

pub struct Attempt {
    pub url: String,
    listener: TcpListener,
    redirect: String,
    verifier: String,
    state: String,
    client_id: String,
}

/// Prepares a sign-in: opens the local callback port and builds the URL for the browser.
pub fn begin(accounts: &str, client_id: &str) -> std::io::Result<Attempt> {
    let listener = TcpListener::bind(("127.0.0.1", PORT)).or_else(|_| TcpListener::bind(("127.0.0.1", 0)))?;
    let redirect = format!("http://127.0.0.1:{}/callback", listener.local_addr()?.port());
    let (verifier, state) = (random(64), random(24));
    let url = format!(
        "{accounts}/authorize?client_id={}&response_type=code&redirect_uri={}&scope={}&state={state}&code_challenge_method=S256&code_challenge={}",
        enc(client_id), enc(&redirect), enc(SCOPES), b64url(&sha256(verifier.as_bytes()))
    );
    Ok(Attempt { url, listener, redirect, verifier, state, client_id: client_id.into() })
}

/// Waits for the browser to come back, then trades the code for tokens.
pub fn finish(http: &Http, a: Attempt, cancel: &Arc<AtomicBool>) -> std::result::Result<Tokens, ApiError> {
    let other = |s: &str| ApiError::Other(s.into());
    a.listener.set_nonblocking(true).map_err(|e| other(&e.to_string()))?;
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(300) {
        if cancel.load(Ordering::Relaxed) {
            return Err(other("Sign-in cancelled"));
        }
        let Ok((mut s, _)) = a.listener.accept() else {
            std::thread::sleep(Duration::from_millis(60));
            continue;
        };
        let Some(q) = request_query(&mut s) else {
            reply(&mut s, false, "Not found");
            continue;
        };
        let get = |k: &str| q.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        // Anything without our one-time state value did not come from this sign-in.
        if get("state") != Some(&a.state) {
            reply(&mut s, false, "This page does not belong to the current sign-in.");
            continue;
        }
        if let Some(e) = get("error") {
            reply(&mut s, false, "Sign-in was not completed. You can close this tab.");
            return Err(other(if e == "access_denied" { "You declined access on Spotify's page" } else { e }));
        }
        let Some(code) = get("code") else { continue };
        let r = http.token(&[
            ("grant_type", "authorization_code"), ("code", code), ("redirect_uri", &a.redirect),
            ("client_id", &a.client_id), ("code_verifier", &a.verifier),
        ]);
        let ok = r.is_ok();
        reply(&mut s, ok, if ok { "You're signed in. You can close this tab." } else { "Spotify did not accept the sign-in. Return to Dashify for details." });
        return take(&r?, &a.client_id, None);
    }
    Err(other("Sign-in timed out after five minutes"))
}

fn request_query(s: &mut TcpStream) -> Option<Vec<(String, String)>> {
    let _ = s.set_nonblocking(false);
    let mut b = vec![];
    let mut chunk = [0u8; 2048];
    while b.len() < 16384 && !b.windows(4).any(|w| w == b"\r\n\r\n") && crate::win::readable(s, Duration::from_secs(3)) {
        match s.read(&mut chunk) {
            Ok(n) if n > 0 => b.extend_from_slice(&chunk[..n]),
            _ => break,
        }
    }
    let line = String::from_utf8_lossy(&b).lines().next()?.to_string();
    let q = line.strip_prefix("GET /callback?")?.split(' ').next()?.to_string();
    Some(q.split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.into(), dec(v))).collect())
}

fn dec(s: &str) -> String {
    let (b, mut o, mut i) = (s.as_bytes(), vec![], 0);
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match b[i] {
            b'%' if i + 2 < b.len() && hex(b[i + 1]).is_some() && hex(b[i + 2]).is_some() => {
                o.push((hex(b[i + 1]).unwrap() * 16 + hex(b[i + 2]).unwrap()) as u8);
                i += 2;
            }
            b'+' => o.push(b' '),
            c => o.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&o).into()
}

fn reply(s: &mut TcpStream, ok: bool, msg: &str) {
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>Dashify</title><style>body{{margin:0;height:100vh;display:grid;place-items:center;\
background:radial-gradient(at 30% 20%,#2b4a6b,#0c1118 70%);color:#eef3fa;font:500 20px 'Segoe UI Variable Text','Segoe UI',sans-serif}}</style><p>{msg}</p>"
    );
    let _ = write!(
        s, "HTTP/1.1 {}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        if ok { "200 OK" } else { "400 Bad Request" }, body.len()
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pkce_matches_rfc7636_example() {
        let v = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(b64url(&sha256(v.as_bytes())), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_eq!(random(64).len(), 86);
        assert_ne!(random(64), random(64));
    }
    #[test]
    fn sealed_sessions_round_trip_and_hide_their_contents() {
        let s = b"refresh-token-value";
        let c = dpapi(s, true).unwrap();
        assert!(!c.windows(s.len()).any(|w| w == s));
        assert_eq!(dpapi(&c, false).unwrap(), s);
    }
    #[test]
    fn decodes_queries() {
        assert_eq!(dec("a%2Fb+c%zz%C3%A9"), "a/b c%zz\u{e9}");
    }
}
