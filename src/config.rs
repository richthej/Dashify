//! Settings, paths, logging and the job object that keeps child processes tied to this one.
use crate::model::{Module, Size, What, default_home};
use serde_json::{Value, json};
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::sync::OnceLock;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::*;

pub fn dir() -> PathBuf {
    static D: OnceLock<PathBuf> = OnceLock::new();
    D.get_or_init(|| {
        let d = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Dashify");
        let _ = std::fs::create_dir_all(&d);
        d
    }).clone()
}

pub static LOG: OnceLock<std::sync::Mutex<std::fs::File>> = OnceLock::new();
#[macro_export]
macro_rules! log {
    ($($t:tt)*) => {
        if let Some(f) = $crate::config::LOG.get() {
            use std::io::Write;
            let _ = writeln!(f.lock().unwrap(), "{} {}", $crate::spotify::auth::now(), format!($($t)*));
        }
    };
}

#[derive(Clone, Debug)]
pub struct Config {
    pub client_id: String,
    pub soloist: String,
    pub use_soloist: bool,
    pub viz: usize,
    /// Frames per second while music plays; 0 follows the display.
    pub fps: u32,
    /// 0 light, 1 balanced, 2 full
    pub quality: usize,
    /// 0 clear .. 1 frosted
    pub frost: f32,
    pub volume: u8,
    pub size: (i32, i32),
    /// Blocks on the home page, top to bottom.
    pub home: Vec<Module>,
    /// Which Claude model chooses the daily picks, an index into `claude::MODELS`.
    pub model: usize,
    /// Ask for new picks once a day without being told to.
    pub daily: bool,
}
fn read_home(v: &Value) -> Vec<Module> {
    let Some(a) = v.as_array() else { return default_home() };
    let mut out: Vec<Module> = vec![];
    for m in a {
        let Some(what) = m["what"].as_str().and_then(What::parse) else { continue };
        let size = [Size::Half, Size::Wide, Size::Tall].into_iter().find(|s| m["size"].as_str() == Some(s.name())).unwrap_or(Size::Wide);
        if !out.iter().any(|o| o.what == what) {
            out.push(Module { what, size });
        }
    }
    out
}
fn write_home(h: &[Module]) -> Value {
    h.iter().map(|m| json!({ "what": m.what.key(), "size": m.size.name() })).collect()
}
impl Default for Config {
    fn default() -> Self {
        Config { client_id: String::new(), soloist: String::new(), use_soloist: true, viz: 0, fps: 120, quality: 1, frost: 0.55, volume: 70, size: (1320, 840), home: default_home(), model: 0, daily: true }
    }
}
impl Config {
    fn path() -> PathBuf {
        dir().join("settings.json")
    }
    pub fn load() -> Self {
        let d = Config::default();
        let v: Value = std::fs::read(Self::path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
        let n = |k: &str, d: i64| v[k].as_i64().unwrap_or(d);
        Config {
            client_id: v["client_id"].as_str().unwrap_or("").into(),
            soloist: v["soloist"].as_str().unwrap_or("").into(),
            use_soloist: v["use_soloist"].as_bool().unwrap_or(d.use_soloist),
            viz: (n("viz", 0).max(0) as usize).min(crate::gfx::VIZ_COUNT - 1),
            fps: n("fps", d.fps as i64).clamp(0, 500) as u32,
            quality: n("quality", d.quality as i64).clamp(0, 2) as usize,
            frost: v["frost"].as_f64().unwrap_or(d.frost as f64).clamp(0.0, 1.0) as f32,
            volume: n("volume", d.volume as i64).clamp(0, 100) as u8,
            home: read_home(&v["home"]),
            model: (n("model", 0).max(0) as usize).min(crate::claude::MODELS.len() - 1),
            daily: v["daily"].as_bool().unwrap_or(d.daily),
            size: (n("w", d.size.0 as i64).clamp(400, 16000) as i32, n("h", d.size.1 as i64).clamp(300, 16000) as i32),
        }
    }
    pub fn to_json(&self) -> Value {
        json!({
            "client_id": self.client_id, "soloist": self.soloist, "use_soloist": self.use_soloist, "viz": self.viz, "fps": self.fps,
            "quality": self.quality, "frost": self.frost, "volume": self.volume, "w": self.size.0, "h": self.size.1,
            "home": write_home(&self.home), "model": self.model, "daily": self.daily,
        })
    }
    pub fn save(&self) {
        if cfg!(test) {
            return; // tests must never touch the real settings
        }
        let _ = std::fs::write(Self::path(), serde_json::to_vec_pretty(&self.to_json()).unwrap());
    }
}

/// Puts a child in a job that Windows closes with us, so the player never outlives the app.
pub fn tie_to_us(c: &std::process::Child) {
    static JOB: OnceLock<isize> = OnceLock::new();
    unsafe {
        let j = *JOB.get_or_init(|| {
            let Ok(j) = CreateJobObjectW(None, None) else { return 0 };
            let mut i = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            i.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let _ = SetInformationJobObject(j, JobObjectExtendedLimitInformation, &i as *const _ as _, size_of_val(&i) as u32);
            j.0 as isize
        });
        if j != 0 {
            let _ = AssignProcessToJobObject(HANDLE(j as _), HANDLE(c.as_raw_handle()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Kind;
    #[test]
    fn home_layouts_survive_saving_and_bad_files() {
        let h = vec![
            Module { what: What::Pin(Kind::Playlist, "a:b".into()), size: Size::Half },
            Module { what: What::Visuals, size: Size::Wide },
            Module { what: What::Liked, size: Size::Tall },
        ];
        assert_eq!(read_home(&write_home(&h)), h);
        assert_eq!(read_home(&Value::Null), default_home(), "older settings files have no layout");
        assert!(read_home(&json!([])).is_empty(), "an emptied page stays empty");
        let odd = json!([{ "what": "liked", "size": "?" }, { "what": "liked" }, { "what": "pin:nope:1" }, { "what": "pin:album:" }, 7]);
        assert_eq!(read_home(&odd), [Module { what: What::Liked, size: Size::Wide }]);
        assert!(What::ALL.iter().all(|w| What::parse(&w.key()).as_ref() == Some(w)));
    }
}
