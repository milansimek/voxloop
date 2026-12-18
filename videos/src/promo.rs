//! Signal / Return — Director's Cut
mod plane;
mod shots;
use crate::{FPS, HEIGHT, WIDTH};
use fframes::{
    AudioMap, AudioTimestamp::*, AudioTrack, Ducking, Duration, FFramesContext, Frame, Scenes,
    Shader, ShaderUniforms, Svgr, Video, svgr,
};

const TITLE: f32 = 4.3;
const DRUM: f32 = 6.6;
const ROUTE: f32 = 11.1;
const LIVE: f32 = 14.8;
const SPEED: f32 = 16.2;
const TUNNEL: f32 = 44.63;
const DROP: f32 = 1393. / FPS as f32;
const INSTALL: f32 = 49.5;
const END: f32 = 57.5;
#[derive(Clone, Copy, PartialEq)]
enum Shot {
    Incoming,
    Agent,
    Key,
    Title,
    Drum,
    Route,
    Live,
    Speed,
    Queue,
    Pill,
    Android,
    Dark,
    Files,
    Share,
    Disk,
    Lock,
    Voices,
    Engines,
    Dictionary,
    Tunnel,
    Rust,
    Platforms,
    Terminal,
    Logo,
}
use Shot::*;
const CUTS: &[(f32, Shot)] = &[
    (0., Incoming),
    (1.5, Agent),
    (3.1, Key),
    (TITLE, Title),
    (DRUM, Drum),
    (ROUTE, Route),
    (LIVE, Live),
    (SPEED, Speed),
    (18.5, Queue),
    (20., Pill),
    (22.3, Android),
    (25.8, Dark),
    (29.3, Files),
    (32., Share),
    (34.8, Disk),
    (37., Lock),
    (39.3, Voices),
    (41.8, Engines),
    (43.1, Dictionary),
    (TUNNEL, Tunnel),
    (DROP, Rust),
    (48.1, Platforms),
    (INSTALL, Terminal),
    (53.75, Logo),
];
const VO: &[(f32, &str)] = &[
    (0.02, "incoming.wav"),
    (1.51, "ready.wav"),
    (3.42, "ship.wav"),
    (TITLE + 0.17, "brand.wav"),
    (DRUM + 0.05, "queue.wav"),
    (ROUTE + 0.04, "route.wav"),
    (LIVE, "codex.wav"),
    (SPEED + 0.02, "speed.wav"),
    (20.28, "pill.wav"),
    (22.35, "drag.wav"),
    (25.86, "screen.wav"),
    (27.71, "pause.wav"),
    (29.53, "attach.wav"),
    (32.19, "share.wav"),
    (37.01, "lock.wav"),
    (39.51, "voices.wav"),
    (43.12, "dict.wav"),
    (DROP + 0.04, "rust.wav"),
    (INSTALL + 0.31, "install.wav"),
    (54.13, "end.wav"),
];
#[derive(Debug)]
pub struct PromoVideo {
    signal: Shader,
    tunnel: Shader,
}
impl PromoVideo {
    pub fn new() -> Self {
        Self {
            signal: Shader::sksl(include_str!("promo/signal.sksl")),
            tunnel: Shader::sksl(include_str!("promo/tunnel.sksl")),
        }
    }
}
impl Video for PromoVideo {
    const FPS: usize = FPS;
    const WIDTH: usize = WIDTH;
    const HEIGHT: usize = HEIGHT;
    fn duration(&self) -> Duration<'_> {
        Duration::Seconds(END)
    }
    fn define_scenes(&self) -> Scenes<'_> {
        Scenes::from(vec![])
    }
    fn audio(&self) -> AudioMap<'_> {
        let mut tracks = Vec::new();
        // Remove two and four bars from the demo, reprise two bars of resolve.
        // Silence the score's residual tail during the riser's 100 ms vacuum.
        for (start, end, offset) in [
            (2., 10.32, 0.),
            (10.28, 31.82, 12.28),
            (31.78, DROP - 0.10, 41.78),
            (DROP, 51.12, DROP + 10.),
            (51.08, END, 57.08),
        ] {
            tracks.push(
                AudioTrack::new("music_v3.wav", Second(start)..Second(end))
                    .offset(offset)
                    .gain_db(-3.5)
                    .fade_in(if start == DROP { 0. } else { 0.04 })
                    .fade_out(0.04)
                    .duck(Ducking {
                        depth_db: -4.5,
                        ..Default::default()
                    }),
            );
        }
        for &(start, file) in VO {
            tracks.push(
                AudioTrack::new(file, Second(start)..Eof)
                    .voice()
                    .normalize_lufs(-15.),
            );
        }
        for (at, file, gain) in [
            (0., "vl_route_ping.wav", -14.),
            (3.23, "vl_key_thock_down.wav", -5.),
            (4.03, "vl_key_thock_up.wav", -6.),
            (TITLE, "vl_impact_warm.wav", -9.),
            (ROUTE + 1.88, "vl_route_ping.wav", -14.),
            (LIVE - 0.11, "vl_route_ping.wav", -15.),
            (SPEED, "vl_impact_warm.wav", -12.),
            (24.05, "vl_bubble_tap.wav", -10.),
            (25.8, "vl_bubble_tap.wav", -12.),
            (29.3, "vl_shutter_soft.wav", -5.),
            (35.69, "vl_impact_warm.wav", -9.),
            (38.14, "vl_lock_verify.wav", -10.),
            // The final 100 ms of the 2.20 s riser are the pre-drop vacuum.
            (DROP - 2.20, "vl_tension_riser.wav", -6.),
            (DROP, "vl_impact_warm.wav", -6.),
            (INSTALL, "vl_key_thock_down.wav", -7.),
            (53.75, "vl_impact_warm.wav", -9.),
        ] {
            tracks.push(AudioTrack::new(file, Second(at)..Eof).gain_db(gain));
        }
        AudioMap::from(tracks)
    }
    fn render_frame<'a>(&'a self, frame: Frame, ctx: &FFramesContext<'a, '_>) -> Svgr<'a> {
        let clock = frame.global_index as f32 / FPS as f32;
        let i = CUTS.partition_point(|&(start, _)| start <= clock) - 1;
        let (start, shot) = CUTS[i];
        let t = clock - start;
        let left = CUTS.get(i + 1).map_or(END, |c| c.0) - clock;
        let level = VO
            .iter()
            .rev()
            .find(|c| c.0 <= clock)
            .and_then(|&(at, name)| {
                let a = ctx.get_audio(name)?;
                let begin = ((clock - at - 0.045).max(0.) * a.sample_rate() as f32) as usize;
                a.get_range(begin..begin + a.sample_rate() as usize / 10)
            })
            .filter(|s| !s.is_empty())
            .map_or(0., |s| {
                ((s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt() * 5.).min(1.)
            });
        let (axis, bend, power) = match shot {
            Title | Logo => (0.286, 0.19, 0.64),
            Lock => (0.46, 0.18, 0.17),
            Incoming | Agent | Speed | Live => (0.69, 0.105, 1.),
            Rust | Platforms => (0.5, 0.36, 0.7),
            Drum => (0.5, 0.16, 0.12),
            Terminal | Dictionary => (0.86, 0.14, 0.38),
            _ => (0.5, 0.31, 0.22),
        };
        let sweep = if matches!(shot, Key | Dark | Disk | Terminal) {
            (1. - left / 0.38).max(0.)
        } else {
            0.
        };
        let bg = if shot == Tunnel {
            self.tunnel.draw(
                &frame,
                ShaderUniforms::new()
                    .float("uTime", t)
                    .float("uCharge", t / (DROP - TUNNEL))
                    .float(
                        "uFlood",
                        ((0.4 - left) / (0.4 - 1. / FPS as f32)).clamp(0., 1.),
                    ),
            )
        } else {
            self.signal.draw(
                &frame,
                ShaderUniforms::new()
                    .float("clock", clock)
                    .float("axis", axis)
                    .float("bend", bend)
                    .float("power", power)
                    .float("speech", level)
                    .float(
                        "radius",
                        match shot {
                            Title | Logo => 264. + 85. * (1. - shots::ease(t, 0., 0.46)),
                            Lock => 434.,
                            Drum => 195.,
                            _ => 0.,
                        },
                    )
                    .float("age", t)
                    .float("lock", if shot == Lock { 1. } else { 0. })
                    .float("sweep", sweep),
            )
        };
        let body = shots::draw(&frame, ctx, shot, t, left, level);
        svgr!(<svg xmlns="http://www.w3.org/2000/svg" width={WIDTH} height={HEIGHT}>
            <image width="1920" height="1080" href={bg.href()}/>{body}
        </svg>)
    }
}
