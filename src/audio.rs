use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

#[derive(Debug, Clone, Copy, Default)]
pub struct AudioState {
    pub volume_percent: u32,
    pub muted: bool,
    pub available: bool,
}

fn get_endpoint_volume() -> windows::core::Result<IAudioEndpointVolume> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
        device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
    }
}

pub fn read_audio_state() -> AudioState {
    match get_endpoint_volume() {
        Ok(ep) => unsafe {
            let level = ep.GetMasterVolumeLevelScalar().unwrap_or(0.0);
            let muted = ep.GetMute().map(|b| b.as_bool()).unwrap_or(false);
            AudioState {
                volume_percent: (level * 100.0).round().clamp(0.0, 100.0) as u32,
                muted,
                available: true,
            }
        },
        Err(_) => AudioState::default(),
    }
}

pub fn toggle_mute() -> AudioState {
    if let Ok(ep) = get_endpoint_volume() {
        unsafe {
            let currently_muted = ep.GetMute().map(|b| b.as_bool()).unwrap_or(false);
            let _ = ep.SetMute(!currently_muted, std::ptr::null());
        }
    }
    read_audio_state()
}

/// Sets master output volume directly to `scalar` (0.0..=1.0).
pub fn set_volume_scalar(scalar: f32) {
    if let Ok(ep) = get_endpoint_volume() {
        unsafe {
            let next = scalar.clamp(0.0, 1.0);
            let _ = ep.SetMasterVolumeLevelScalar(next, std::ptr::null());
            let _ = ep.SetMute(next <= 0.001, std::ptr::null());
        }
    }
}

/// Adjusts master output volume by `delta` (e.g. `+0.05` or `-0.05`).
pub fn adjust_volume(delta: f32) -> AudioState {
    if let Ok(ep) = get_endpoint_volume() {
        unsafe {
            let current = ep.GetMasterVolumeLevelScalar().unwrap_or(0.5);
            let next = (current + delta).clamp(0.0, 1.0);
            let _ = ep.SetMasterVolumeLevelScalar(next, std::ptr::null());
            if next > 0.0 {
                let _ = ep.SetMute(false, std::ptr::null());
            }
        }
    }
    read_audio_state()
}
