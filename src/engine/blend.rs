//! `mix-blend-mode`: how an element's colours mix with what is under it, as the compositing
//! standard defines each way.

use super::raster::Premul;

/// A way colours mix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Blend {
    /// The element is laid over what is under it.
    #[default]
    Normal,
    /// Darker, as two films over each other.
    Multiply,
    /// Lighter, as two lights on each other.
    Screen,
    /// Multiply or screen, by how light what is under is.
    Overlay,
    /// The darker of the two.
    Darken,
    /// The lighter of the two.
    Lighten,
    /// What is under brightened to match.
    ColorDodge,
    /// What is under darkened to match.
    ColorBurn,
    /// Multiply or screen, by how light the element is.
    HardLight,
    /// A softer hard light.
    SoftLight,
    /// How far apart the two are.
    Difference,
    /// Like difference, with less contrast.
    Exclusion,
    /// The hue of the element, with the saturation and luminosity under it.
    Hue,
    /// The saturation of the element.
    Saturation,
    /// The hue and saturation of the element.
    Color,
    /// The luminosity of the element.
    Luminosity,
}

impl Blend {
    /// The way a `mix-blend-mode` keyword names.
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "normal" | "plus-lighter" => Self::Normal,
            "multiply" => Self::Multiply,
            "screen" => Self::Screen,
            "overlay" => Self::Overlay,
            "darken" => Self::Darken,
            "lighten" => Self::Lighten,
            "color-dodge" => Self::ColorDodge,
            "color-burn" => Self::ColorBurn,
            "hard-light" => Self::HardLight,
            "soft-light" => Self::SoftLight,
            "difference" => Self::Difference,
            "exclusion" => Self::Exclusion,
            "hue" => Self::Hue,
            "saturation" => Self::Saturation,
            "color" => Self::Color,
            "luminosity" => Self::Luminosity,
            _ => return None,
        })
    }

    /// One channel mixed, for the ways that mix each channel on its own.
    fn channel(self, below: f32, above: f32) -> f32 {
        match self {
            Self::Normal | Self::Hue | Self::Saturation | Self::Color | Self::Luminosity => above,
            Self::Multiply => below * above,
            Self::Screen => below + above - below * above,
            Self::Overlay => Self::HardLight.channel(above, below),
            Self::Darken => below.min(above),
            Self::Lighten => below.max(above),
            Self::ColorDodge => match () {
                _ if below == 0.0 => 0.0,
                _ if above >= 1.0 => 1.0,
                _ => (below / (1.0 - above)).min(1.0),
            },
            Self::ColorBurn => match () {
                _ if below >= 1.0 => 1.0,
                _ if above <= 0.0 => 0.0,
                _ => 1.0 - ((1.0 - below) / above).min(1.0),
            },
            Self::HardLight => match above <= 0.5 {
                true => Self::Multiply.channel(below, 2.0 * above),
                false => Self::Screen.channel(below, 2.0 * above - 1.0),
            },
            Self::SoftLight => {
                if above <= 0.5 {
                    below - (1.0 - 2.0 * above) * below * (1.0 - below)
                } else {
                    let d = match below <= 0.25 {
                        true => ((16.0 * below - 12.0) * below + 4.0) * below,
                        false => below.sqrt(),
                    };
                    below + (2.0 * above - 1.0) * (d - below)
                }
            }
            Self::Difference => (below - above).abs(),
            Self::Exclusion => below + above - 2.0 * below * above,
        }
    }

    /// A colour mixed, for every way.
    fn mix(self, below: [f32; 3], above: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Hue => set_lum(set_sat(above, sat(below)), lum(below)),
            Self::Saturation => set_lum(set_sat(below, sat(above)), lum(below)),
            Self::Color => set_lum(above, lum(below)),
            Self::Luminosity => set_lum(below, lum(above)),
            _ => std::array::from_fn(|i| self.channel(below[i], above[i])),
        }
    }

    /// What is left of a pixel when `above` is laid over `below` mixing this way. Both are
    /// premultiplied by their alpha.
    pub fn composite(self, below: Premul, above: Premul) -> Premul {
        if above.a <= 0.0 {
            return below;
        }
        let straight = |c: Premul| -> [f32; 3] {
            match c.a > 0.0 {
                true => [c.r / c.a, c.g / c.a, c.b / c.a].map(|v| v.clamp(0.0, 1.0)),
                false => [0.0; 3],
            }
        };
        let (cb, cs) = (straight(below), straight(above));
        let mixed = self.mix(cb, cs);
        let (ab, as_) = (below.a, above.a);
        let channel = |i: usize| {
            (1.0 - ab) * as_ * cs[i]
                + ab * as_ * mixed[i].clamp(0.0, 1.0)
                + (1.0 - as_) * ab * cb[i]
        };
        Premul {
            r: channel(0),
            g: channel(1),
            b: channel(2),
            a: as_ + ab * (1.0 - as_),
        }
    }
}

fn lum([r, g, b]: [f32; 3]) -> f32 {
    0.3 * r + 0.59 * g + 0.11 * b
}

fn clip_color(c: [f32; 3]) -> [f32; 3] {
    let l = lum(c);
    let (n, x) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
    c.map(|v| {
        let mut v = v;
        if n < 0.0 && l - n != 0.0 {
            v = l + (v - l) * l / (l - n);
        }
        if x > 1.0 && x - l != 0.0 {
            v = l + (v - l) * (1.0 - l) / (x - l);
        }
        v
    })
}

fn set_lum(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - lum(c);
    clip_color(c.map(|v| v + d))
}

fn sat(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

fn set_sat(c: [f32; 3], s: f32) -> [f32; 3] {
    let (max, min) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    if max <= min {
        return [0.0; 3];
    }
    c.map(|v| (v - min) * s / (max - min))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opaque([r, g, b]: [f32; 3]) -> Premul {
        Premul { r, g, b, a: 1.0 }
    }

    #[test]
    fn colours_mix_as_the_standard_says() {
        let mixed = |mode: Blend, below, above| {
            let p = mode.composite(opaque(below), opaque(above));
            [p.r, p.g, p.b].map(|v| (v * 1000.0).round() / 1000.0)
        };
        assert_eq!(
            mixed(Blend::Multiply, [0.5, 1.0, 0.2], [0.5, 0.5, 1.0]),
            [0.25, 0.5, 0.2]
        );
        assert_eq!(
            mixed(Blend::Screen, [0.5, 0.0, 1.0], [0.5, 0.5, 0.0]),
            [0.75, 0.5, 1.0]
        );
        // Overlay keeps the light parts of what is under light and the dark parts dark.
        assert_eq!(
            mixed(Blend::Overlay, [0.2, 0.8, 0.5], [0.5, 0.5, 0.5]),
            [0.2, 0.8, 0.5]
        );
        assert_eq!(
            mixed(Blend::HardLight, [0.2, 0.8, 0.5], [0.5, 0.5, 0.5]),
            [0.2, 0.8, 0.5]
        );
        assert_eq!(
            mixed(Blend::Difference, [0.2, 0.8, 0.5], [0.5, 0.5, 0.5]),
            [0.3, 0.3, 0.0]
        );
        // Grey's lightness with red's hue: still red, lighter.
        let light = mixed(Blend::Luminosity, [1.0, 0.0, 0.0], [0.5, 0.5, 0.5]);
        assert!(
            light[0] > light[1] && light[1] == light[2] && light[1] > 0.0,
            "{light:?}"
        );
        // A clear element leaves what is under it, and over nothing it is itself.
        let clear = Premul {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        };
        assert_eq!(
            Blend::Multiply.composite(opaque([0.1, 0.2, 0.3]), clear),
            opaque([0.1, 0.2, 0.3])
        );
        let alone = Blend::Multiply.composite(clear, opaque([0.4, 0.5, 0.6]));
        assert_eq!([alone.r, alone.g, alone.b, alone.a], [0.4, 0.5, 0.6, 1.0]);
    }
}
