//! System media controls: hardware media keys, the lock screen and the volume flyout.
use crate::model::Track;
use crate::prelude::*;
use windows::Foundation::{TypedEventHandler, Uri};
use windows::Media::*;
use windows::Storage::Streams::RandomAccessStreamReference;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Play,
    Pause,
    Next,
    Prev,
}

pub struct Media {
    c: SystemMediaTransportControls,
}

impl Media {
    pub fn new(hwnd: HWND, on: impl Fn(Button) + Send + 'static) -> Result<Self> {
        unsafe {
            let i: ISystemMediaTransportControlsInterop = windows::core::factory::<SystemMediaTransportControls, _>()?;
            let c: SystemMediaTransportControls = i.GetForWindow(hwnd)?;
            for f in [SystemMediaTransportControls::SetIsPlayEnabled, SystemMediaTransportControls::SetIsPauseEnabled, SystemMediaTransportControls::SetIsNextEnabled, SystemMediaTransportControls::SetIsPreviousEnabled] {
                f(&c, true)?;
            }
            let on = std::sync::Mutex::new(on);
            c.ButtonPressed(&TypedEventHandler::new(move |_, e: windows::core::Ref<SystemMediaTransportControlsButtonPressedEventArgs>| {
                let b = match e.ok()?.Button()? {
                    SystemMediaTransportControlsButton::Play => Button::Play,
                    SystemMediaTransportControlsButton::Pause => Button::Pause,
                    SystemMediaTransportControlsButton::Next => Button::Next,
                    SystemMediaTransportControlsButton::Previous => Button::Prev,
                    _ => return Ok(()),
                };
                on.lock().unwrap()(b);
                Ok(())
            }))?;
            Ok(Media { c })
        }
    }
    pub fn show(&self, t: Option<&Track>, playing: bool) {
        let run = || -> Result<()> {
            self.c.SetIsEnabled(t.is_some())?;
            self.c.SetPlaybackStatus(match (t, playing) {
                (None, _) => MediaPlaybackStatus::Closed,
                (_, true) => MediaPlaybackStatus::Playing,
                _ => MediaPlaybackStatus::Paused,
            })?;
            if let Some(t) = t {
                let d = self.c.DisplayUpdater()?;
                d.SetType(MediaPlaybackType::Music)?;
                let m = d.MusicProperties()?;
                m.SetTitle(&HSTRING::from(&t.name))?;
                m.SetArtist(&HSTRING::from(t.by()))?;
                m.SetAlbumTitle(&HSTRING::from(&t.album.name))?;
                if t.cover.starts_with("https://") {
                    d.SetThumbnail(&RandomAccessStreamReference::CreateFromUri(&Uri::CreateUri(&HSTRING::from(&t.cover))?)?)?;
                }
                d.Update()?;
            }
            Ok(())
        };
        if let Err(e) = run() {
            crate::log!("media controls: {e}");
        }
    }
}
