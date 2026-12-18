pub mod promo;
pub mod walkthrough;

use std::process::ExitCode;

use fframes::{EncoderOptions, MediaProvider, RenderOptions, Video, cli, include_media_dir};
use fframes_skia_renderer::{
    SkiaFFramesRenderer, SkiaPipelineConcurrencyPolicy, SkiaPipelineConfig,
    vulkan::SkiaVulkanCtx,
};

// Every file in `media/` is embedded into the binary. Fonts are addressed by family name + weight.
include_media_dir!(pub struct StudioMedia, "media");

pub const WIDTH: usize = 1920;
pub const HEIGHT: usize = 1080;
pub const FPS: usize = 30;

pub const FONT_DISPLAY: &str = "Inter Display";
pub const FONT_SANS: &str = "Inter";
pub const FONT_MONO: &str = "JetBrains Mono";

/// Shared headless Skia (Vulkan) CLI runner used by every video binary in this studio.
pub fn run_video<'a, V: Video + Send + Sync>(
    video: &V,
    media: &'a dyn MediaProvider<'a>,
    default_output: &str,
    audio_mix: fframes::AudioMixOptions,
) -> ExitCode {
    let gpu = SkiaVulkanCtx::new(V::WIDTH, V::HEIGHT).expect("Vulkan Skia GPU context");

    cli::new(
        video,
        RenderOptions {
            media: Some(media),
            audio_mix,
            default_font: FONT_SANS,
            video_encoder_options: EncoderOptions {
                preferred_encoder: Some("libx264"),
                codec_params: Some(&[("crf", "20"), ("preset", "medium"), ("tune", "animation")]),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .default_output(default_output)
    .backend(
        SkiaFFramesRenderer::new_vulkan(
            &gpu,
            SkiaPipelineConfig {
                concurrency_policy: SkiaPipelineConcurrencyPolicy::MaxPerformance,
                ..Default::default()
            },
        )
        .expect("Skia Vulkan renderer"),
    )
    .run()
}
