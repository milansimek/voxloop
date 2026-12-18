#[cfg(all(
    not(test),
    feature = "dynamic-linking",
    any(target_os = "macos", target_os = "linux"),
    not(target_feature = "crt-static"),
))]
use fframes_dylib as _;

use std::path::PathBuf;
use std::process::ExitCode;

use fframes::{CombinedMediaProvider, MediaDirectory, MediaProvider, StaticMediaProvider};
use voxloop_videos::{StudioMedia, promo::PromoVideo, run_video};

fn resolve_audio_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("VOXLOOP_VIDEO_AUDIO_DIR")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir);
    }
    let local = PathBuf::from("audio/promo");
    if local.exists() {
        return local;
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    let base = PathBuf::from(home).join(".local/share/voxloop/releases/videos/audio");
    let crisp = base.join("promo-crisp-tech-lead");
    if crisp.exists() {
        return crisp;
    }
    base.join("promo")
}

fn main() -> ExitCode {
    let static_media = StudioMedia::prepare().expect("prepare studio media");
    let audio_path = resolve_audio_dir();
    let audio_dir = MediaDirectory::read_folder(&audio_path)
        .expect("read promo runtime audio directory (set VOXLOOP_VIDEO_AUDIO_DIR)");
    let runtime_media = audio_dir
        .process_media_source()
        .expect("decode promo runtime audio & captions");
    let combined = CombinedMediaProvider::from([
        &static_media as &dyn MediaProvider,
        &runtime_media as &dyn MediaProvider,
    ]);

    let video = PromoVideo::new(&static_media);
    run_video(&video, &combined, "out/voxloop-promo.mp4")
}
