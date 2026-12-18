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
use voxloop_videos::{StudioMedia, run_video, walkthrough::WalkthroughVideo};

fn resolve_audio_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("VOXLOOP_VIDEO_AUDIO_DIR")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir);
    }
    let local = PathBuf::from("audio/walkthrough");
    if local.exists() {
        return local;
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".local/share/voxloop/releases/videos/audio/walkthrough")
}

fn main() -> ExitCode {
    let static_media = StudioMedia::prepare().expect("prepare studio media");
    let audio_path = resolve_audio_dir();
    let runtime_dir = MediaDirectory::read_folder(&audio_path)
        .expect("read walkthrough runtime audio folder (set VOXLOOP_VIDEO_AUDIO_DIR)");
    let runtime_media = runtime_dir
        .process_media_source()
        .expect("process walkthrough runtime audio media");
    let combined = CombinedMediaProvider::from([
        &static_media as &dyn MediaProvider<'_>,
        &runtime_media as &dyn MediaProvider<'_>,
    ]);

    let video = WalkthroughVideo::new(&static_media);
    run_video(
        &video,
        &combined,
        "out/voxloop-walkthrough.mp4",
        Default::default(),
    )
}
