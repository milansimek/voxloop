use crate::{FONT_DISPLAY, FONT_MONO};
use fframes::{FFramesContext, Svgr, svgr};
const WHITE: &str = "#fffaf4";
const INK: &str = "#09090b";
const HOT: &str = "#ff782f";
const MUTE: &str = "#cac6c2";
const ORANGE: &str = "#ea580c";
pub fn ease(t: f32, start: f32, len: f32) -> f32 {
    1. - (1. - ((t - start) / len).clamp(0., 1.)).powi(3)
}
fn text(x: f32, y: f32, size: f32, color: &'static str, value: impl ToString) -> Svgr<'static> {
    let family = if size < 42. { FONT_MONO } else { FONT_DISPLAY };
    let weight = if size < 42. {
        500
    } else if size < 95. {
        600
    } else {
        800
    };
    svgr!(<text x={x} y={y} text-anchor="middle" font-family={family} font-size={size}
        font-weight={weight} fill={color}>{value.to_string()}</text>)
}
fn pose(x: f32, y: f32, k: f32) -> String {
    format!("translate({x} {y}) scale({k})")
}
fn iris(x: f32, y: f32, t: f32, level: f32, r: f32) -> Svgr<'static> {
    let rays = (0..180)
        .map(|i| {
            let a = i as f32 * 2.;
            let phase = a.to_radians();
            let h = (phase * 3. + t * 3.).sin() + (phase * 7. - t * 4.).cos() * 0.5;
            let len = 11. + (1.5 + h) * (19. + level * 17.);
            let lit = (phase - t * 2.).cos();
            svgr!(<line transform={format!("rotate({a})")} x1="0" x2="0" y1={r} y2={r+len}
            stroke={if lit>0.95{WHITE}else if lit>0.3{"#ffbc58"}else{HOT}}
            stroke-linecap="round" stroke-width="4" opacity={0.70+0.19*h}/>)
        })
        .collect::<Vec<_>>();
    svgr!(<g transform={pose(x,y,ease(t,0.,0.55))}>{rays}</g>)
}
fn waveform(x: f32, y: f32, t: f32, level: f32) -> Svgr<'static> {
    let bars = (0..37)
        .map(|i| {
            let f = i as f32;
            let h = 5.
                + (16. + 45. * level) * (1. + (f * 0.84 - t * 9.).sin() * 0.7) * (f * 0.085).sin();
            svgr!(<rect x={x+f*16.-292.} y={y-h} width="8" height={h*2.} rx="4" fill={HOT}/>)
        })
        .collect::<Vec<_>>();
    svgr!(<g>{bars}</g>)
}
fn mark<'a>(ctx: &FFramesContext<'a, '_>, x: f32, y: f32, size: f32) -> Svgr<'a> {
    if size < 1. {
        return Svgr::empty();
    }
    let Some(img) = ctx.get_image("mark.png") else {
        return Svgr::empty();
    };
    svgr!(<image x={x-size/2.} y={y-size/2.} width={size} height={size} href={img.href()}/>)
}
use super::Shot::{self, *};
pub(super) fn draw<'a>(
    frame: &fframes::Frame,
    ctx: &FFramesContext<'a, '_>,
    n: Shot,
    t: f32,
    left: f32,
    level: f32,
) -> Svgr<'a> {
    let p = ease(t, 0., 0.32);
    let q = ease(t, 0.21, 0.38);
    let mut v = Vec::new();
    match n {
        Incoming | Agent | Live => {
            let (label, line) = match n {
                Incoming => ("INCOMING MESSAGE", "Claude Code"),
                Agent => (
                    "CLAUDE CODE",
                    if t < 0.82 {
                        "Tests passed."
                    } else {
                        "Ship it?"
                    },
                ),
                _ => ("CODEX", "Deployed. All green."),
            };
            let hit = if n == Agent && t >= 0.82 {
                ease(t, 0.82, 0.18)
            } else {
                p
            };
            v.push(text(960., 234., 38., HOT, label));
            v.push(text(
                960.,
                496.,
                (if n == Live { 146. } else { 207. }) * (1.12 - 0.12 * hit),
                WHITE,
                line,
            ));
            v.push(waveform(960., 936., t, level));
        }
        Title | Logo => {
            v.push(mark(ctx, 960., 309., 198. + t * 3. + 65. * (1. - p)));
            v.push(text(
                960.,
                741.,
                222. + 65. * (1. - p),
                WHITE,
                if n == Title { "VoxLoop" } else { "voxloop.sh" },
            ));
            v.push(svgr!(<g opacity={q}>{text(960.,854.,if n==Title{57.}else{38.},WHITE,if n==Title{"Hands-free voice for coding agents."}else{"github.com/milansimek/voxloop   ·   MIT"})}</g>));
        }
        Drum => {
            v.push(text(960., 98., 33., HOT, "5 HARNESSES"));
            v.push(text(
                960.,
                179.,
                51.,
                WHITE,
                "Claude Code   ·   Antigravity   ·   Codex   ·   OpenCode   ·   Hermes",
            ));
            let names = [
                "prod-eu-1",
                "gpu-04",
                "dev-ws",
                "k8s-12",
                "subagent-auth",
                "subagent-ui",
                "mac-studio",
                "subagent-db",
            ];
            let mut nodes = Vec::new();
            for i in 0..28 {
                let f = i as f32;
                let side = if i % 2 == 0 { -1. } else { 1. };
                let a = f * 2.4 + t * 0.84;
                let z = 355. * a.sin();
                let k = 1700. / (1700. - z);
                let (x, y) = if i < 8 {
                    (
                        side * (514. + 78. * a.cos()) * k,
                        (f / 2.).floor() * 136. - 204. + 22. * a.sin(),
                    )
                } else {
                    (
                        side * (510. + 211. * a.cos()) * k,
                        222. * (a * 1.5).sin() * k,
                    )
                };
                nodes.push((z, i, x, y, k));
            }
            nodes.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut labels = Vec::new();
            for (_, i, x, y, k) in nodes {
                let f = i as f32;
                let u = (t * 0.87 + f * 0.31).fract();
                let bend = if y < 0. { -88. } else { 88. };
                let path = format!("M{x} {y} Q{} {} 0 0", x * 0.36, y + bend);
                let px = (1. - u) * (x * (1. - u) + 0.72 * u * x);
                let py = (1. - u) * (y * (1. - u) + 2. * u * (y + bend));
                let alpha = ease(t, f * 0.024, 0.42) * if i < 8 { 0.86 } else { 0.24 };
                v.push(svgr!(<g transform="translate(960 540)" opacity={alpha}>
                    <path d={path} fill="none" stroke={HOT} stroke-width={k*2.} opacity="0.56"/>
                    <circle cx={px} cy={py} r={10.*k} fill={HOT} opacity="0.28"/>
                    <circle cx={px} cy={py} r={4.*k} fill={WHITE}/>
                    <circle cx={x} cy={y} r={22.*k} fill={HOT} opacity="0.23"/>
                    <circle cx={x} cy={y} r={9.*k} fill={HOT}/>
                </g>));
                if let Some(name) = names.get(i) {
                    labels.push(svgr!(<g transform={pose(960.+x,500.+y,k)} opacity={ease(t,f*0.07,0.35)}>
                        <rect x="-151" y="-32" width="302" height="56" rx="28" fill="#121114" stroke="#574438"/>
                        {text(0.,7.,30.,WHITE,name)}
                    </g>));
                }
            }
            v.extend(labels);
            v.push(mark(ctx, 960., 540., 150.));
            v.push(svgr!(<g opacity={ease(t,0.7,0.42)}>{text(960.,908.,80.,WHITE,"Unlimited agents & subagents")}</g>));
            v.push(svgr!(<g opacity={ease(t,2.4,0.42)}>{text(960.,994.,54.,HOT,"20+ remote servers")}</g>));
        }
        Speed => {
            v.push(text(960., 235., 37., HOT, "LOCAL SPEECH TO TEXT"));
            let ms = (240. * ease(t, 0., 1.15)).round() as u32;
            v.push(text(960., 553., 302., WHITE, format!("~{ms} ms")));
            v.push(text(960., 933., 52., WHITE, "Parakeet TDT 0.6B v3"));
        }
        Route => {
            v.push(text(960., 182., 102., WHITE, "Say the session name."));
            for (i, s) in [
                "codex · gpu-04",
                "subagent-db · prod-eu-1",
                "claude · dev-ws",
            ]
            .iter()
            .enumerate()
            {
                let d = i as f32 - 1.;
                let y = 540. + d * 169.;
                let u = ((t - 0.94) / 0.94).clamp(0., 1.);
                let lit = i == 1 && u >= 1.;
                let path = format!("M 687 540 C 885 540 875 {y} 1080 {y}");
                v.push(svgr!(<g opacity={if i==1{1.}else{0.46}}>
                    <path d={path} fill="none" stroke={if i==1{HOT}else{MUTE}} stroke-width="3"/>
                    <rect x="1080" y={y-65.} rx="36" width="688" height="130" fill={if lit{HOT}else{INK}} stroke="#676568"/>
                    {text(1424.,y+14.,40.,if lit{INK}else{WHITE},s)}
                </g>));
                if i == 1 {
                    v.push(svgr!(<g><circle cx={687.+u*393.} cy="540" r="32" fill={HOT} opacity="0.28"/>
                        <circle cx={687.+u*393.} cy="540" r="13" fill={WHITE}/></g>));
                }
            }
            v.push(waveform(395., 540., t, level));
            v.push(text(395., 711., 55., WHITE, "“subagent-db”"));
            v.push(text(
                960.,
                902.,
                53.,
                WHITE,
                "20+ servers   /   60 s conversation lock",
            ));
        }
        Key => {
            let down = ease(t, 0.13, 0.09) - ease(t, 0.93, 0.14);
            v.push(iris(960., 433., t, level * down, 302.));
            let travel = 54. * down;
            v.push(svgr!(<g transform={pose(960.,430.,0.84+0.16*p)}>
                <defs>
                    <linearGradient id="wall">
                        <stop stop-color="#161519"/><stop offset="0.09" stop-color="#716e71"/>
                        <stop offset="0.21" stop-color="#39373c"/><stop offset="0.80" stop-color="#29272c"/>
                        <stop offset="0.93" stop-color="#504a46"/><stop offset="1" stop-color="#161417"/>
                    </linearGradient>
                    <linearGradient id="cap" x2="0" y2="1">
                        <stop stop-color={if down>0.4{"#ff8b38"}else{"#514f55"}}/>
                        <stop offset="1" stop-color={if down>0.4{"#c03904"}else{"#1d1b20"}}/>
                    </linearGradient>
                </defs>
                <rect x="-257" y="-115" width="514" height="332" rx="66" fill="#08080a" stroke="#5b5452" stroke-width="4"/>
                <rect x="-248" y={-162.+travel} width="496" height={360.-travel} rx="61" fill="url(#wall)"/>
                <g transform={pose(0.,travel,1.)}>
                    <path d="M-163 -178 H163 Q213 -178 220 -134 L246 56 Q252 114 193 114 H-193 Q-252 114 -246 56 L-220 -134 Q-213 -178 -163 -178Z" fill="url(#cap)" stroke="#ffdfbc" stroke-opacity="0.64" stroke-width="3"/>
                    <path d="M-213 -125 Q-206 -169 -163 -169 H163 Q206 -169 213 -125" fill="none" stroke="#fff" stroke-opacity="0.32" stroke-width="4"/>
                    {text(0.,2.,83.,WHITE,"RightAlt")}
                </g>
            </g>));
            v.push(text(960., 911., 94., WHITE, "“Ship it.”"));
            v.push(text(960., 984., 30., MUTE, "PUSH TO TALK"));
        }
        Queue | Pill => {
            let collapse = if n == Queue {
                ease(0.5 - left, 0., 0.5)
            } else {
                1.
            };
            let dock = if n == Pill { ease(t, 0.28, 0.79) } else { 0. };
            let ide_scale = 0.86;
            let ide_y = 480.;
            if n == Queue {
                let screen = super::plane::draw(
                    ctx,
                    frame,
                    n,
                    t,
                    1310. - 350. * collapse,
                    535.,
                    (0.63 + 0.034 * t) * (1. - 0.74 * collapse),
                );
                v.push(svgr!(<g opacity={1.-collapse}>{screen}
                    {text(480.,455.,111.,WHITE,"Your queue.")}
                    {text(480.,596.,99.,HOT,"Out of the way.")}
                </g>));
            } else {
                let ide = super::plane::draw(ctx, frame, n, t, 960., ide_y, ide_scale);
                v.push(svgr!(<g opacity={p}>{ide}</g>));
            }
            // Dock onto the exact centre of the captured RightAlt overlay.
            let k = 0.94 + (0.39 * ide_scale - 0.94) * dock;
            let x = 960. + 397. * ide_scale * dock;
            let y = 534. + (ide_y + 385. * ide_scale - 534.) * dock;
            v.push(svgr!(<g opacity={collapse*(1.-ease(t,1.04,0.12)*dock)} transform={pose(x,y,k)}>
                <rect x="-611" y="-95" width="1222" height="226" rx="113" fill="#251107" opacity="0.10"/>
                <rect x="-610" y="-110" width="1220" height="220" rx="110" fill={INK}/>
                <circle cx="-489" cy="0" r={22.+level*12.} fill={HOT}/>
                {waveform(-73.,0.,t,level)}
                {text(396.,17.,49.,WHITE,format!("0:0{}",t as u32))}
            </g>));
            if n == Pill {
                v.push(svgr!(<g opacity={dock}>{text(960.,1007.,36.,WHITE,"244 × 44   /   FLOATING HUD")}</g>));
            }
        }
        Android | Dark => {
            let time = t + if n == Dark { 3.5 } else { 0. };
            let x = 530. + (time * 0.74).sin() * 32.;
            let off = ease(time, 3.5, 0.25);
            let scale = 0.59 + 0.09 * ease(time, 0., 0.6);
            v.push(super::plane::draw(ctx, frame, n, time, x, 540., scale));
            {
                v.push(svgr!(<g transform={pose(x,540.,scale)}>
                    <g opacity={ease(time,0.53,0.27)}>{text(0.,331.,26.,MUTE,"2 more in queue")}</g>
                    <rect x="-320" y="-655" width="640" height="1310" rx="85" fill={INK} stroke="#57575e" stroke-width="5" opacity={off}/>
                    <g opacity={off}>{waveform(0.,0.,time,level)}</g>
                </g>));
            }
            if off < 1. {
                let dx = x + 149. - 273. * ease(time, 0.81, 0.9);
                let dy = 757. - 352. * ease(time, 0.77, 0.95);
                v.push(svgr!(<g transform={pose(dx,dy,0.55+0.45*ease(time,0.42,0.55))} opacity={1.-off}>
                    <circle r={93.+15.*(t*5.).sin()} fill={HOT} opacity="0.2"/>
                    <circle r="67" fill={ORANGE}/>
                    <rect x="-13" y="-34" width="26" height="44" rx="13" fill={WHITE}/>
                    <path d="M-25 -5 A25 25 0 0 0 25 -5 M0 20V35 M-13 35H13" stroke={WHITE} stroke-width="5" fill="none"/>
                </g>));
            }
            let lines = if n == Android {
                [
                    "ANDROID   /   58 dp",
                    "Drag it.",
                    "Tap it.",
                    "Talk over any app.",
                ]
            } else {
                [
                    "ANDROID FOREGROUND SERVICE",
                    "Screen off.",
                    "Mic on.",
                    "Hardware echo cancellation",
                ]
            };
            for (i, (y, size, col)) in [
                (275., 34., HOT),
                (468., 126., WHITE),
                (601., 126., WHITE),
                (750., 51., WHITE),
            ]
            .into_iter()
            .enumerate()
            {
                let z = ease(t, i as f32 * if n == Android { 0.61 } else { 0.4 }, 0.32);
                v.push(svgr!(<g opacity={z}>{text(1300.+(1.-z)*105.,y,size,col,lines[i])}</g>));
            }
            if n == Dark {
                v.push(svgr!(<g opacity={ease(t,1.78,0.26)}>{text(1300., 830., 34., MUTE, "YouTube + media auto-pause")}</g>));
            }
        }
        Share => {
            v.push(svgr!(<rect width="1920" height="1080" fill="#f3f0e9"/>));
            v.push(super::plane::draw(
                ctx,
                frame,
                n,
                t,
                530. - 85. * (1. - p),
                542.,
                0.64 + t * 0.022,
            ));
            v.push(text(1390., 352., 37., ORANGE, "DESKTOP & ANDROID"));
            v.push(text(1390., 502., 108., INK, "Screenshots"));
            v.push(text(1390., 620., 108., INK, "& 50 MB Files"));
            v.push(svgr!(<g opacity={q}>{text(1390.,738.,33.,INK,"Voice capture · Ctrl+V · Share-to-Record")}</g>));
        }
        Files | Disk => {
            let elapsed = if n == Disk { 4. + t * 1.32 } else { t * 1.55 };
            let flight = ease(elapsed, 4., 1.68);
            v.push(svgr!(<rect width="1920" height="1080" fill="#f3f0e9"/>));
            v.push(text(
                960.,
                244.,
                if n == Files { 109. } else { 122. },
                INK,
                if n == Files {
                    "“Attach screenshot.”"
                } else {
                    "Up to 50 MB."
                },
            ));
            if flight > 0. {
                v.push(svgr!(<g opacity={ease(elapsed,5.25,0.4)}>
                    <rect x="540" y="450" width="840" height="244" rx="46" fill={INK}/>
                    {text(960.,548.,38.,HOT,"~/agent/attachments/")}
                    {text(960.,631.,52.,WHITE,"Saved to disk.")}
                </g>));
            }
            for (i, s) in ["PNG", "PDF", "LOG", "URL"].iter().enumerate() {
                let j = i as f32;
                let spread = ease(elapsed, 0.82 + j * 0.14, 0.82);
                let u = ease(elapsed, 4. + j * 0.31, 0.71);
                let x = 960. + (j - 1.5) * 328. * spread * (1. - u);
                let y = 557. + (elapsed * 2.7 + j).sin() * 13.
                    - 175. * (u * std::f32::consts::PI).sin();
                let tr = format!(
                    "{} rotate({})",
                    pose(x, y, (1. - u) * (0.6 + 0.4 * ease(elapsed, 0., 0.48))),
                    (j - 1.5) * (88. - 84. * spread + u * 115.)
                );
                let color = if i == 0 { ORANGE } else { INK };
                if u < 1. && (i == 0 || spread > 0.) {
                    v.push(svgr!(<g transform={tr} opacity={if i==0{1.}else{spread}}>
                        <path d="M-89 -149 H41 L114 -76 V125 Q114 149 90 149 H-89 Q-114 149 -114 124 V-124 Q-114 -149 -89 -149" fill={color}/>
                        <path d="M41 -149 V-96 Q41 -76 61 -76 H114" fill="#fff" opacity="0.36"/>
                        {text(0.,76.,59.,WHITE,s)}
                    </g>));
                }
            }
            v.push(text(
                960.,
                908.,
                53.,
                INK,
                if n == Files {
                    "Say it on desktop."
                } else {
                    "Files and links, straight to your agent."
                },
            ));
        }
        Lock => {
            v.push(iris(960., 497., t, level, 224.));
            v.push(text(
                960.,
                535.,
                123.,
                WHITE,
                format!("{} ms", (18. * ease(t, 0., 1.14)).round()),
            ));
            v.push(text(960., 612., 34., HOT, "LOCAL CAM++"));
            v.push(text(960., 965., 76., WHITE, "Only My Voice"));
        }
        Voices => {
            let focus = ease(t, 0.64, 0.38) + ease(t, 1.52, 0.38);
            v.push(svgr!(<defs>
                <filter id="bokeh"><feGaussianBlur stdDeviation="13"/></filter>
            </defs>));
            for i in -1i32..4 {
                let d = i as f32 - focus;
                let k = 1. - 0.51 * d.abs().min(1.);
                let hue = ["#5ad5ef", HOT, "#b494ff"][i.rem_euclid(3) as usize];
                let glow = (0..42)
                    .map(|j| {
                        let r = j as f32;
                        svgr!(<circle cy={r*1.35} r={205.-r*3.6} fill={INK} opacity="0.064"/>)
                    })
                    .collect::<Vec<_>>();
                let orb = svgr!(<g transform={pose(960.+d*575.,545.+(t*4.+d).sin()*16.,k)}>
                    <circle r="206" fill={hue} stroke={WHITE} stroke-width="2"/>{glow}
                    <path d="M-163 -92 Q-106 -196 22 -186" stroke={WHITE} stroke-width="6" stroke-linecap="round" fill="none" opacity="0.65"/>
                    <g transform="scale(0.52)">{waveform(0.,0.,t,level)}</g>
                </g>);
                if d.abs() > 0.44 {
                    v.push(svgr!(<g filter="url(#bokeh)" opacity="0.61">{orb}</g>));
                } else {
                    v.push(orb);
                }
            }
            v.push(text(
                960.,
                237.,
                142.,
                WHITE,
                format!("{} voices", (163. * ease(t, 0., 0.52)).round()),
            ));
            v.push(text(
                960.,
                922.,
                72.,
                WHITE,
                ["Chirp 3 HD", "Local Qwen3-TTS", "Kokoro CPU"][focus.round() as usize],
            ));
        }
        Engines => {
            v.push(text(
                960.,
                246.,
                72.,
                WHITE,
                "Settings  /  Server & Devices",
            ));
            v.push(super::plane::draw(
                ctx,
                frame,
                n,
                t,
                960.,
                610.,
                1.16 + 0.14 * t,
            ));
        }
        Dictionary => {
            v.push(text(960., 263., 80., WHITE, "Your developer dictionary."));
            let change = ease(t, 0.51, 0.27);
            v.push(svgr!(<g opacity={1.-change}>
                {text(960.,601.-95.*change,159.,MUTE,"“cube control”")}
            </g>));
            v.push(svgr!(<g opacity={change}>
                {text(960.,683.-82.*change,196.,HOT,"kubectl")}
            </g>));
            v.push(waveform(960., 808., t, level));
        }
        Tunnel => {}
        Rust => {
            let slam = ease(t, 0.78, 0.17);
            let scale = 1.22 - 0.22 * ease(t, 0., 0.18);
            let kick = 17. * (-15. * t).exp() * (49. * t).sin();
            v.push(svgr!(<rect width="1920" height="1080" fill={ORANGE}/>));
            v.push(svgr!(<g transform={pose(960.,540.+kick,scale)}>
                {text(0.,99.-220.*slam,289.-53.*slam,"#000000","ALL RUST.")}
            </g>));
            v.push(svgr!(<g opacity={slam}>{text(960.,727.,245.+52.*(1.-slam),WHITE,"ZERO NODE.")}</g>));
        }
        Platforms => {
            for (i, s) in ["Linux", "Windows", "macOS", "Android"].iter().enumerate() {
                let a = ease(t, i as f32 * 0.095, 0.23);
                v.push(svgr!(<g opacity={a}>{text(960.+(1.-a)*470.,293.+i as f32*195.,175.,if i==3{HOT}else{WHITE},s)}</g>));
            }
        }
        Terminal => {
            v.push(text(960., 310., 123., WHITE, "One line to install."));
            let command = "curl -fsSL https://voxloop.sh/install.sh | sh";
            let len = (command.len() as f32 * ((t - 0.18) / 1.66).clamp(0., 1.)) as usize;
            let typed = &command[..len];
            v.push(svgr!(<g transform={pose(960.,535.,0.96+p*0.04)}>
                <rect x="-735" y="-91" width="1470" height="182" rx="35" fill="#19191d" stroke="#59595f" stroke-width="2"/>
                {text(-636.,14.,41.,HOT,"$")}
                <text x="-578" y="14" font-family={FONT_MONO} font-weight="500" font-size="41" fill={WHITE}>{typed.to_string()}</text>
                <rect x={-574.+len as f32*24.6} y="-30" width="17" height="52" fill={HOT} opacity={if len<command.len()||t.fract()<0.54{1.}else{0.}}/>
            </g>));
            v.push(text(
                960.,
                751.,
                37.,
                WHITE,
                "Linux  /  macOS  /  Windows  /  Android",
            ));
        }
    }
    svgr!(<g>{v}</g>)
}
