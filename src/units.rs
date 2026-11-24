//! Layout units: lengths in 1/64 of a CSS pixel, the fixed-point grid Chrome lays out on.

use std::fmt;
use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub, SubAssign};

/// A length in 1/64 pixel steps.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Lu(pub i32);

const ONE: i32 = 64;
const MAX: i32 = i32::MAX;
const MIN: i32 = i32::MIN;

impl Lu {
    /// Zero.
    pub const ZERO: Self = Self(0);
    /// The largest length, used for unbounded available space.
    pub const MAX: Self = Self(MAX);
    /// The smallest step.
    pub const EPSILON: Self = Self(1);

    /// A whole number of pixels.
    pub const fn px(px: i32) -> Self {
        Self(px.saturating_mul(ONE))
    }

    /// Converts from pixels, truncating towards zero as Chrome does.
    pub fn from_f32(px: f32) -> Self {
        Self::clamp_f64(f64::from(px) * 64.0)
    }

    /// Converts from pixels, rounding up to the next step.
    pub fn from_f32_ceil(px: f32) -> Self {
        Self::clamp_f64((f64::from(px) * 64.0).ceil())
    }

    /// Converts from pixels, rounding to the nearest step.
    pub fn from_f32_round(px: f32) -> Self {
        Self::clamp_f64((f64::from(px) * 64.0).round())
    }

    /// Converts from pixels, rounding down.
    pub fn from_f32_floor(px: f32) -> Self {
        Self::clamp_f64((f64::from(px) * 64.0).floor())
    }

    fn clamp_f64(units: f64) -> Self {
        if units.is_nan() {
            Self(0)
        } else {
            Self(units.clamp(f64::from(MIN), f64::from(MAX)) as i32)
        }
    }

    /// The length in pixels.
    pub fn to_f32(self) -> f32 {
        self.0 as f32 / 64.0
    }

    /// The length in pixels, in double precision.
    pub fn to_f64(self) -> f64 {
        f64::from(self.0) / 64.0
    }

    /// The nearest whole pixel, with halves rounding up.
    pub fn round(self) -> i32 {
        ((i64::from(self.0) + 32) >> 6) as i32
    }

    /// The whole pixel at or below.
    pub fn floor(self) -> i32 {
        self.0 >> 6
    }

    /// The whole pixel at or above.
    pub fn ceil(self) -> i32 {
        ((i64::from(self.0) + 63) >> 6) as i32
    }

    /// Whether this is the unbounded sentinel.
    pub fn is_max(self) -> bool {
        self.0 == MAX
    }

    /// The larger of two lengths.
    pub fn max(self, other: Self) -> Self {
        Self(self.0.max(other.0))
    }

    /// The smaller of two lengths.
    pub fn min(self, other: Self) -> Self {
        Self(self.0.min(other.0))
    }

    /// Limits the length to at least zero.
    pub fn clamp_min_zero(self) -> Self {
        Self(self.0.max(0))
    }

    /// Multiplies by a float, truncating the result.
    pub fn scale(self, factor: f32) -> Self {
        Self::clamp_f64(f64::from(self.0) * f64::from(factor))
    }

    /// `self * numerator / denominator` in integer arithmetic.
    pub fn mul_div(self, numerator: Lu, denominator: Lu) -> Self {
        if denominator.0 == 0 {
            return Self(0);
        }
        let value = i64::from(self.0) * i64::from(numerator.0) / i64::from(denominator.0);
        Self(value.clamp(i64::from(MIN), i64::from(MAX)) as i32)
    }

    /// The absolute value.
    pub fn abs(self) -> Self {
        Self(self.0.saturating_abs())
    }
}

impl fmt::Debug for Lu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_f64())
    }
}

impl Add for Lu {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0))
    }
}

impl Sub for Lu {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        Self(self.0.saturating_sub(other.0))
    }
}

impl AddAssign for Lu {
    fn add_assign(&mut self, other: Self) {
        *self = *self + other;
    }
}

impl SubAssign for Lu {
    fn sub_assign(&mut self, other: Self) {
        *self = *self - other;
    }
}

impl Neg for Lu {
    type Output = Self;
    fn neg(self) -> Self {
        Self(self.0.saturating_neg())
    }
}

impl Mul<i32> for Lu {
    type Output = Self;
    fn mul(self, count: i32) -> Self {
        Self(self.0.saturating_mul(count))
    }
}

impl Div<i32> for Lu {
    type Output = Self;
    fn div(self, count: i32) -> Self {
        if count == 0 {
            Self(0)
        } else {
            Self(self.0 / count)
        }
    }
}

impl std::iter::Sum for Lu {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::ZERO, Add::add)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversions_truncate_and_round() {
        assert_eq!(Lu::from_f32(1.99).0, 127);
        assert_eq!(Lu::from_f32_ceil(1.001).0, 65);
        assert_eq!(Lu::px(3).to_f32(), 3.0);
        assert_eq!(Lu(96).round(), 2);
        assert_eq!(Lu(95).round(), 1);
        assert_eq!(Lu(-32).round(), 0);
        assert_eq!(Lu(-33).round(), -1);
        assert_eq!(Lu(65).ceil(), 2);
        assert_eq!(Lu(-1).floor(), -1);
    }
}
