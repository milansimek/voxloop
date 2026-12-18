mod ch1_arch;
mod ch2_install;
mod ch3_vask;
mod ch4_routing;
mod ch5_voices;
mod ch6_outro;
mod theme;

use fframes::{
    AudioMap, AudioTimestamp::*, AudioTrack, Color, Duration, FFramesContext, FadeCurve, Frame,
    Scene, Scenes, Svgr, Video,
};

use crate::{FPS, HEIGHT, StudioMedia, WIDTH};

use self::{
    ch1_arch::Ch1ArchScene,
    ch2_install::Ch2InstallScene,
    ch3_vask::Ch3VaskScene,
    ch4_routing::Ch4RoutingScene,
    ch5_voices::Ch5VoicesScene,
    ch6_outro::Ch6OutroScene,
    theme::{OBSIDIAN_PURE, render_bottom_captions, render_top_chapter_bar},
};

pub struct WalkthroughVideo<'a> {
    pub media: &'a StudioMedia,
    ch1: Ch1ArchScene,
    ch2: Ch2InstallScene,
    ch3: Ch3VaskScene,
    ch4: Ch4RoutingScene,
    ch5: Ch5VoicesScene,
    ch6: Ch6OutroScene,
}

impl<'a> WalkthroughVideo<'a> {
    pub fn new(media: &'a StudioMedia) -> Self {
        Self {
            media,
            ch1: Ch1ArchScene,
            ch2: Ch2InstallScene,
            ch3: Ch3VaskScene,
            ch4: Ch4RoutingScene,
            ch5: Ch5VoicesScene::new(),
            ch6: Ch6OutroScene::new(),
        }
    }
}

impl std::fmt::Debug for WalkthroughVideo<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WalkthroughVideo").finish()
    }
}

impl Video for WalkthroughVideo<'_> {
    const FPS: usize = FPS;
    const WIDTH: usize = WIDTH;
    const HEIGHT: usize = HEIGHT;
    const BACKGROUND_COLOR: Color = Color::hex("#07090E");

    fn duration(&self) -> Duration<'_> {
        Duration::Auto
    }

    fn audio(&self) -> AudioMap<'_> {
        // Soft ambient studio bed (-29.5 LUFS input -> -6.5 dB base, ducked -12 dB under voice
        // so it sits unobtrusively ~24 dB below narration and swells softly during chapter gaps).
        AudioMap::from([
            AudioTrack::new("music.wav", Second(0.0)..Eof)
                .gain_db(-6.5)
                .fade_in(1.2)
                .fade_out(2.2)
                .fade_curve(FadeCurve::EqualPower)
                .duck_under_voice(),
        ])
    }

    fn define_scenes(&self) -> Scenes<'_> {
        Scenes::from(vec![
            &self.ch1 as &dyn Scene,
            &self.ch2,
            &self.ch3,
            &self.ch4,
            &self.ch5,
            &self.ch6,
        ])
    }

    fn render_frame<'a>(&'a self, frame: Frame, ctx: &FFramesContext<'a, '_>) -> Svgr<'a> {
        let global_sec = frame.global_index as f32 / Self::FPS as f32;
        let captions = render_bottom_captions(global_sec, ctx);

        fframes::svgr!(
            <svg xmlns="http://www.w3.org/2000/svg" width={WIDTH} height={HEIGHT} viewBox="0 0 1920 1080">
                // Base obsidian canvas (each chapter paints its own light/cobalt/obsidian/SkSL world!)
                <rect width="1920" height="1080" fill={OBSIDIAN_PURE} />

                // Active scene(s)
                {ctx.render_scenes(&frame)}

                // Adaptive Persistent Top Chapter Progress Bar (light porcelain <-> obsidian glass)
                {render_top_chapter_bar(global_sec)}

                // Persistent Frosted-Dark Bottom Burned-In Captions (100% readable on every world!)
                {captions}
            </svg>
        )
    }
}
