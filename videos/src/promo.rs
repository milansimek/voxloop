//! 63.5-second Director's Cut Commercial Launch Promo Video for VoxLoop.

mod scenes_a;
mod scenes_b;
mod shaders;
mod timing;
mod ui;

use fframes::{
    AudioMap, AudioTimestamp::*, AudioTrack, Color, Ducking, Duration, FFramesContext, Frame,
    Scene, Scenes, Svgr, Video,
    captions::{CaptionClock, CaptionMode, CaptionRect, Captions},
};

use crate::{FONT_SANS, FPS, HEIGHT, StudioMedia, WIDTH};

use scenes_a::{HookScene, PttRoutingScene, TrayScene};
use scenes_b::{CtaScene, PlatformsScene, SessionsScene, VoicesScene};
use timing::TOTAL_DUR;
use ui::{OBSIDIAN_PURE, global_defs};

pub struct PromoVideo<'a> {
    pub media: &'a StudioMedia,
    hook: HookScene,
    tray: TrayScene,
    ptt_routing: PttRoutingScene,
    voices: VoicesScene,
    sessions: SessionsScene,
    platforms: PlatformsScene,
    cta: CtaScene,
    captions: Captions,
}

impl<'a> PromoVideo<'a> {
    pub fn new(media: &'a StudioMedia) -> Self {
        // Crisp burned-in captions positioned cleanly inside our auto-fitted frosted dark pill
        let captions = Captions::from_media(
            "promo_captions.vtt",
            CaptionRect::new(160.0, 906.0, 1600.0, 118.0),
        )
        .font(FONT_SANS, 32)
        .font_weight(600)
        .line_height(1.24)
        .clock(CaptionClock::Global)
        .mode(CaptionMode::Highlight)
        .spoken_fill("#F8FAFC")
        .active_fill("#F8FAFC")
        .upcoming_fill("#F8FAFC");

        Self {
            media,
            hook: HookScene,
            tray: TrayScene,
            ptt_routing: PttRoutingScene::new(),
            voices: VoicesScene::new(),
            sessions: SessionsScene::new(),
            platforms: PlatformsScene::new(),
            cta: CtaScene::new(),
            captions,
        }
    }
}

impl std::fmt::Debug for PromoVideo<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PromoVideo").finish()
    }
}

impl Video for PromoVideo<'_> {
    const FPS: usize = FPS;
    const WIDTH: usize = WIDTH;
    const HEIGHT: usize = HEIGHT;
    const BACKGROUND_COLOR: Color = Color::hex(OBSIDIAN_PURE);

    fn duration(&self) -> Duration<'_> {
        Duration::Auto
    }

    fn audio(&self) -> AudioMap<'_> {
        // 5-act commercial launch score (120 BPM, built-in fade-in, 125ms vacuum breath,
        // +26.7 dB climax drop, and warm Ebmaj9 resolve tail) with smooth vocal ducking
        AudioMap::from([
            AudioTrack::new("music_v3.wav", Second(0.0)..Second(TOTAL_DUR))
                .gain_db(-7.0)
                .duck(Ducking {
                    depth_db: -4.5,
                    ..Default::default()
                }),
        ])
    }

    fn define_scenes(&self) -> Scenes<'_> {
        Scenes::from(vec![
            &self.hook as &dyn Scene,
            &self.tray,
            &self.ptt_routing,
            &self.voices,
            &self.sessions,
            &self.platforms,
            &self.cta,
        ])
    }

    fn render_frame<'a>(&'a self, mut frame: Frame, ctx: &FFramesContext<'a, '_>) -> Svgr<'a> {
        let global_t = frame.global_index as f64 / (FPS as f64);

        // Compute exact bounding box of active caption words so our frosted dark pill hugs
        // the caption with rock-solid contrast on BOTH light Porcelain and dark scenes!
        let caption_pill = self
            .captions
            .words_at(global_t, &mut frame, ctx)
            .ok()
            .and_then(|words| {
                if words.is_empty() {
                    return None;
                }
                let mut min_x = f64::INFINITY;
                let mut min_y = f64::INFINITY;
                let mut max_x = f64::NEG_INFINITY;
                let mut max_y = f64::NEG_INFINITY;
                for w in &words {
                    min_x = min_x.min(w.rect.x);
                    min_y = min_y.min(w.rect.y);
                    max_x = max_x.max(w.rect.x + w.rect.width);
                    max_y = max_y.max(w.rect.y + w.rect.height);
                }
                let pad_x = 34.0;
                let pad_y = 14.0;
                let bx = (min_x - pad_x).clamp(64.0, 1856.0);
                let by = (min_y - pad_y).clamp(880.0, 1020.0);
                let bw = ((max_x - min_x) + pad_x * 2.0).clamp(120.0, 1792.0);
                let bh = ((max_y - min_y) + pad_y * 2.0).clamp(48.0, 148.0);
                let rx = (bh * 0.42).min(28.0);
                Some(fframes::svgr!(
                    <g>
                        <rect
                            x={bx as f32}
                            y={(by + 6.0) as f32}
                            width={bw as f32}
                            height={bh as f32}
                            rx={rx as f32}
                            fill="#02040A"
                            opacity="0.32"
                        />
                        <rect
                            x={bx as f32}
                            y={by as f32}
                            width={bw as f32}
                            height={bh as f32}
                            rx={rx as f32}
                            fill="#090D16"
                            fill-opacity="0.88"
                            stroke="#FFFFFF"
                            stroke-opacity="0.18"
                            stroke-width="1.3"
                        />
                    </g>
                ))
            });

        let caption_svg = self.captions.render(&mut frame, ctx);

        fframes::svgr!(
            <svg xmlns="http://www.w3.org/2000/svg" width={WIDTH} height={HEIGHT} viewBox="0 0 1920 1080">
                {global_defs()}
                {ctx.render_scenes(&frame)}
                {caption_pill}
                {caption_svg}
            </svg>
        )
    }
}
