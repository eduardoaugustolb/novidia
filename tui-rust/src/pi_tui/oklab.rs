//! Port de `pi-tui/oklab.ts` (conversões de Ottosson usadas por `colors.rs`).
//! Matrizes literais do original; `f64` com `cbrt`/`powf` como no TS.

pub type Lab = [f64; 3];

const LINEAR_SRGB_TO_LMS: [[f64; 3]; 3] = [
    [0.4122214708, 0.5363325363, 0.0514459929],
    [0.2119034982, 0.6806995451, 0.1073969566],
    [0.0883024619, 0.2817188376, 0.6299787005],
];
const LMS_TO_LAB: [[f64; 3]; 3] = [
    [0.2104542553, 0.7936177850, -0.0040720468],
    [1.9779984951, -2.4285922050, 0.4505937099],
    [0.0259040371, 0.7827717662, -0.8086757660],
];
const LAB_TO_LMS: [[f64; 3]; 3] = [
    [1.0, 0.3963377774, 0.2158037573],
    [1.0, -0.1055613423, -0.0638541728],
    [1.0, -0.0894841775, -1.2914855480],
];
const LMS_TO_LINEAR_SRGB: [[f64; 3]; 3] = [
    [4.0767416621, -3.3077115913, 0.2309699292],
    [-1.2684380046, 2.6097574011, -0.3413193965],
    [-0.0041960863, -0.7034186147, 1.7076147010],
];

fn mul(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

fn srgb_to_linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f64) -> f64 {
    if c <= 0.0031308 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// `[r,g,b]` em 0..=255 → OkLab.
pub fn rgb_to_oklab(rgb: [u8; 3]) -> Lab {
    let linear = [
        srgb_to_linear(rgb[0] as f64 / 255.0),
        srgb_to_linear(rgb[1] as f64 / 255.0),
        srgb_to_linear(rgb[2] as f64 / 255.0),
    ];
    let lms = mul(&LINEAR_SRGB_TO_LMS, linear);
    let lms_cbrt = [lms[0].cbrt(), lms[1].cbrt(), lms[2].cbrt()];
    mul(&LMS_TO_LAB, lms_cbrt)
}

/// OkLab → `[r,g,b]` linear (sem clamp/gamma final, como `oklabToLinearSrgb`).
pub fn oklab_to_linear_srgb(lab: Lab) -> [f64; 3] {
    let lms = mul(&LAB_TO_LMS, lab);
    let lms_cubed = [
        lms[0] * lms[0] * lms[0],
        lms[1] * lms[1] * lms[1],
        lms[2] * lms[2] * lms[2],
    ];
    mul(&LMS_TO_LINEAR_SRGB, lms_cubed)
}

/// OkLab → `[r,g,b]` 0..=255 (clamp + arredonda, como `linearSrgbToRgb` via gamma).
pub fn oklab_to_rgb(lab: Lab) -> [u8; 3] {
    let linear = oklab_to_linear_srgb(lab);
    [
        to_byte(linear_to_srgb(linear[0])),
        to_byte(linear_to_srgb(linear[1])),
        to_byte(linear_to_srgb(linear[2])),
    ]
}

pub fn linear_srgb_to_rgb(linear: [f64; 3]) -> [u8; 3] {
    [
        to_byte(linear_to_srgb(linear[0])),
        to_byte(linear_to_srgb(linear[1])),
        to_byte(linear_to_srgb(linear[2])),
    ]
}

fn to_byte(c: f64) -> u8 {
    (c.clamp(0.0, 1.0) * 255.0).round() as u8
}

// --- toe / toe_inv (Ottosson) ---

const TOE_K1: f64 = 0.8;
const TOE_K2: f64 = 0.25;

pub fn toe(x: f64) -> f64 {
    let k2x = TOE_K2 * x;
    0.5 * (k2x - 1.0 + ((k2x - 1.0) * (k2x - 1.0) + 4.0 * TOE_K2 * TOE_K2 * x).sqrt())
}

pub fn toe_inv(x: f64) -> f64 {
    (TOE_K1 * x + TOE_K2 * x * x) / (1.0 + TOE_K2 * x)
}

/// Lightness em OkHSL a partir de OkLab (porta `oklabToOkhslLightness`).
pub fn oklab_to_okhsl_lightness(lab: Lab) -> f64 {
    toe(lab[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_colors() {
        // Branco e preto são âncoras exatas.
        let white = rgb_to_oklab([255, 255, 255]);
        assert!((white[0] - 1.0).abs() < 0.01, "{white:?}");
        assert!(oklab_to_rgb(white).iter().all(|&v| v > 250));
        let black = rgb_to_oklab([0, 0, 0]);
        assert!(black.iter().all(|v| v.abs() < 0.001), "{black:?}");
        // Round-trip em cor intermediária.
        let rgb = [242u8, 228, 203];
        let back = oklab_to_rgb(rgb_to_oklab(rgb));
        for i in 0..3 {
            assert!(
                (back[i] as i32 - rgb[i] as i32).abs() <= 1,
                "{back:?} vs {rgb:?}"
            );
        }
    }
}
