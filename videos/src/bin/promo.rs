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
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("audio/promo")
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

    let video = PromoVideo::new();
    let mut mix = fframes::AudioMixOptions::default();
    mix.master_gain_db = 0.55;
    if let Some(limiter) = &mut mix.limiter {
        limiter.ceiling_db = -2.3;
    }
    run_video(&video, &combined, "out/v2-final.mp4", mix)
}
