//! Keeps video off the CPU. Video sites like to send AV1 or VP9 because it saves them traffic,
//! even to PCs whose graphics chip can't decode it. Telling them what the chip can do gets a
//! format it handles instead.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use windows::core::{Interface, Result};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;

pub static ENABLED: AtomicBool = AtomicBool::new(true);
/// Codec names, as they appear in media types, that would be decoded in software.
static SLOW: OnceLock<Vec<String>> = OnceLock::new();

/// Finds out what the graphics chip decodes, or recalls it from last time. For a worker.
pub fn detect(file: PathBuf) {
    let age = std::fs::metadata(&file).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
    let known = age.filter(|a| *a < Duration::from_secs(7 * 86_400)).and_then(|_| std::fs::read_to_string(&file).ok());
    let slow = match known {
        Some(s) => s.split_whitespace().map(str::to_string).collect(),
        None => {
            // Without an answer, change nothing.
            let slow = ask_driver().unwrap_or_default();
            let _ = std::fs::write(&file, slow.join(" "));
            slow
        }
    };
    let _ = SLOW.set(slow);
}

fn ask_driver() -> Result<Vec<String>> {
    unsafe {
        let mut device = None;
        D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_VIDEO_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, None)?;
        let video: ID3D11VideoDevice = device.ok_or(windows::core::Error::empty())?.cast()?;
        let profiles: Vec<_> = (0..video.GetVideoDecoderProfileCount()).filter_map(|i| video.GetVideoDecoderProfile(i).ok()).collect();
        let mut slow = Vec::new();
        if !profiles.contains(&D3D11_DECODER_PROFILE_AV1_VLD_PROFILE0) {
            slow.push("av01".into());
        }
        if !profiles.contains(&D3D11_DECODER_PROFILE_VP9_VLD_PROFILE0) {
            slow.extend(["vp9".into(), "vp09".into()]);
        }
        Ok(slow)
    }
}

/// A script for video sites, to run before their own. `None` if there's nothing to tell them.
pub fn script() -> Option<String> {
    let slow = SLOW.get().filter(|s| !s.is_empty() && ENABLED.load(Ordering::Relaxed))?;
    Some(format!(
        "(()=>{{if(!/(^|\\.)(youtube|youtube-nocookie|twitch|vimeo|dailymotion)\\.(com|tv)$/.test(location.hostname))return;\
         const slow=/{}/i,M=window.MediaSource,C=window.MediaCapabilities,V=HTMLMediaElement.prototype;\
         if(M){{const f=M.isTypeSupported;M.isTypeSupported=function(t){{return!slow.test(t)&&f.call(this,t)}}}}\
         if(C){{const f=C.prototype.decodingInfo;C.prototype.decodingInfo=function(c){{return slow.test(c?.video?.contentType||'')?Promise.resolve({{supported:false,smooth:false,powerEfficient:false}}):f.call(this,c)}}}}\
         const p=V.canPlayType;V.canPlayType=function(t){{return slow.test(t)?'':p.call(this,t)}}}})()",
        slow.join("|")
    ))
}
