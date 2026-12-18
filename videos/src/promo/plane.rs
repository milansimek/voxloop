use super::{Shot, shots::ease};
use fframes::{FFramesContext, Frame, Shader, ShaderUniforms, Svgr, svgr};
use std::sync::LazyLock;

static PLANE: LazyLock<Shader> = LazyLock::new(|| Shader::sksl(include_str!("plane.sksl")));

/// Coordinates and scale refer to the unpadded, frontal capture.
pub(super) fn draw(
    ctx: &FFramesContext<'_, '_>,
    frame: &Frame,
    shot: Shot,
    t: f32,
    x: f32,
    y: f32,
    scale: f32,
) -> Svgr<'static> {
    use Shot::*;
    // Source pixels, opening yaw/pitch in degrees and time to square up.
    let (file, w, h, yaw, pitch, duration) = match shot {
        Queue => ("feature-queue-routing.png", 1080., 1360., 27., -8., 1.24),
        Pill => ("feature-ptt-hud.png", 1440., 1008., -18., 7., 0.79),
        Android | Dark => ("phone.png", 642., 1320., -34., -9., 0.81),
        Share => ("feature-attachments.png", 1120., 1360., -31., 8., 1.55),
        Engines => ("engines.png", 1160., 382., 26., -13., 0.93),
        _ => return Svgr::empty(),
    };
    let Some(image) = ctx.get_image(file) else {
        return Svgr::empty();
    };
    // Dark continues Android without restarting the camera.
    let progress = if shot == Dark {
        1.
    } else {
        (t / duration).clamp(0., 1.)
    };
    let tilt = (1. - progress).powi(2);
    let (sy, cy) = (yaw * tilt).to_radians().sin_cos();
    let (sp, cp) = (pitch * tilt).to_radians().sin_cos();
    let hud_mask = if shot == Pill {
        1. - ease(t, 1.04, 0.12)
    } else {
        0.
    };
    let phone = matches!(shot, Android | Dark);
    let layer = PLANE.draw(
        frame,
        ShaderUniforms::new()
            .image("capture", image)
            .float2("sizePx", w, h)
            .float4("rotation", sy, cy, sp, cp)
            .float("pixel", scale.recip())
            .float("progress", progress)
            .float("phone", if phone { 1. } else { 0. })
            .float("hudMask", hud_mask),
    );
    // Allow room for the near corners and the displaced penumbra.
    let (width, height) = (w + 512., h + 512.);
    svgr!(<g transform={format!("translate({x} {y}) scale({scale})")}>
        <image x={-width/2.} y={-height/2.} width={width} height={height} href={layer.href()}/>
    </g>)
}
