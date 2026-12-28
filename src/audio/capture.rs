//! Loopback capture. Prefers hearing only the player's process, so visualizers never react to
//! notification sounds or a video call; falls back to whatever the default output is playing.
use super::Tap;
use crate::prelude::*;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{IUnknown, implement};

pub const OFF: u32 = u32::MAX;
pub const SYSTEM: u32 = 0;

/// Owns the capture thread. `aim` switches what it listens to: a process id, SYSTEM, or OFF.
pub struct Capture {
    target: Arc<AtomicU32>,
}

impl Capture {
    pub fn start(tap: Arc<Tap>) -> Self {
        let target = Arc::new(AtomicU32::new(OFF));
        let t = target.clone();
        std::thread::Builder::new().name("capture".into()).spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            loop {
                let aim = t.load(Ordering::Relaxed);
                if aim == OFF {
                    std::thread::sleep(Duration::from_millis(120));
                    continue;
                }
                if let Err(e) = run(aim, &t, &tap) {
                    crate::log!("capture of {aim} stopped: {e}");
                    // A dead process or a changed output device: try again shortly.
                    std::thread::sleep(Duration::from_millis(700));
                }
            }
        }).expect("capture thread");
        Capture { target }
    }
    pub fn aim(&self, at: u32) {
        self.target.store(at, Ordering::Relaxed);
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Done(Mutex<Sender<()>>);
impl IActivateAudioInterfaceCompletionHandler_Impl for Done_Impl {
    fn ActivateCompleted(&self, _: windows::core::Ref<IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        let _ = self.0.lock().unwrap().send(());
        Ok(())
    }
}

pub fn float_stereo(rate: u32) -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16, nChannels: 2, nSamplesPerSec: rate, nAvgBytesPerSec: rate * 8,
        nBlockAlign: 8, wBitsPerSample: 32, cbSize: 0,
    }
}

unsafe fn process_client(pid: u32) -> Result<IAudioClient> {
    unsafe {
        let mut params = AUDIOCLIENT_ACTIVATION_PARAMS { ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, ..Default::default() };
        params.Anonymous.ProcessLoopbackParams = AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
            TargetProcessId: pid, ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
        };
        // The blob points at our stack, so the variant must never free it.
        let mut pv = std::mem::ManuallyDrop::new(PROPVARIANT::default());
        let inner = &mut *pv.Anonymous.Anonymous;
        inner.vt = VT_BLOB;
        inner.Anonymous.blob = BLOB { cbSize: size_of_val(&params) as u32, pBlobData: &mut params as *mut _ as *mut u8 };
        let (tx, rx) = channel();
        let handler: IActivateAudioInterfaceCompletionHandler = Done(Mutex::new(tx)).into();
        let op = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&*pv as *const _), &handler)?;
        rx.recv_timeout(Duration::from_secs(4)).map_err(|_| Error::from(E_FAIL))?;
        let (mut hr, mut unk): (_, Option<IUnknown>) = (HRESULT(0), None);
        op.GetActivateResult(&mut hr, &mut unk)?;
        hr.ok()?;
        unk.ok_or(Error::from(E_FAIL))?.cast()
    }
}

use windows::core::HRESULT;

unsafe fn run(aim: u32, target: &AtomicU32, tap: &Tap) -> Result<()> {
    unsafe {
        let system = aim == SYSTEM;
        let (client, rate, channels) = if system {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let dev = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let c: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
            let f = c.GetMixFormat()?;
            let (tag, ch, rate, bits) = ((*f).wFormatTag as u32, (*f).nChannels as usize, (*f).nSamplesPerSec, (*f).wBitsPerSample);
            let r = c.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 400_000, 0, f, None);
            CoTaskMemFree(Some(f as _));
            r?;
            // Shared-mode mix formats are 32-bit float on every supported Windows version.
            if bits != 32 || (tag != WAVE_FORMAT_IEEE_FLOAT && tag != WAVE_FORMAT_EXTENSIBLE) {
                return Err(E_NOTIMPL.into());
            }
            (c, rate, ch)
        } else {
            let c = process_client(aim)?;
            let f = float_stereo(48000);
            c.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
                400_000, 0, &f, None,
            )?;
            (c, 48000, 2)
        };
        let ev = CreateEventW(None, false, false, None)?;
        if !system {
            client.SetEventHandle(ev)?;
        }
        let cap: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        tap.rate.store(rate as u64, Ordering::Relaxed);
        crate::log!("capturing {} at {rate} Hz", if system { "system output".into() } else { format!("process {aim}") });
        let mut mono = Vec::with_capacity(4096);
        let r = (|| -> Result<()> {
            while target.load(Ordering::Relaxed) == aim {
                WaitForSingleObject(ev, if system { 8 } else { 100 });
                while cap.GetNextPacketSize()? > 0 {
                    let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                    cap.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                    mono.clear();
                    if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                        mono.resize(frames as usize * 2, 0.0);
                    } else {
                        let s = std::slice::from_raw_parts(data as *const f32, frames as usize * channels);
                        for f in s.chunks_exact(channels) {
                            mono.extend([f[0], f[if channels > 1 { 1 } else { 0 }]]);
                        }
                    }
                    tap.push(&mono);
                    cap.ReleaseBuffer(frames)?;
                }
            }
            Ok(())
        })();
        let _ = client.Stop();
        let _ = CloseHandle(ev);
        r
    }
}
