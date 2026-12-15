/// 2^53: the largest magnitude at which `f64` holds every integer exactly.
const MAX_EXACT_FLOAT: f64 = 9_007_199_254_740_992.0;

/// A monetary amount in major units, such as `14900` HUF or `19.95` EUR.
///
/// Every integer type and `f64` convert into `Amount`, so API calls accept plain
/// literals without strings or casts. The value is checked against the currency
/// when it is used: HUF must be whole, EUR and USD allow at most two decimals.
/// `NaN`, infinities, negative values and excess precision such as `1.001` are
/// rejected, and the gateway receives an exact decimal string (`"14900"`, `"12.70"`).
///
/// ```
/// use laravel_cib_payment::{Amount, format_amount};
///
/// assert_eq!(format_amount(14900, "HUF").unwrap(), "14900");
/// assert_eq!(format_amount(12.7, "EUR").unwrap(), "12.70");
/// assert_eq!(format_amount(Amount::from(0.1 + 0.2), "USD").unwrap(), "0.30");
/// assert!(format_amount(1.001, "EUR").is_err());
/// assert!(format_amount(14900.5, "HUF").is_err());
/// assert!(format_amount(f64::NAN, "EUR").is_err());
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Amount(Repr);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Repr {
    Whole(i128),
    Decimal(f64),
}

impl Default for Repr {
    fn default() -> Self {
        Self::Whole(0)
    }
}

impl Amount {
    /// Wrap a major-unit `f64`, for example `Amount::new(19.95)`.
    pub const fn new(value: f64) -> Self {
        Self(Repr::Decimal(value))
    }

    /// Convert to exact minor units with `decimals` fraction digits (0 for HUF, 2 for EUR/USD).
    ///
    /// A float is accepted when it is the nearest `f64` to such a decimal (`19.95`) or lies
    /// within `1e-6` of it after scaling (`0.1 + 0.2`). Anything else returns `None`.
    pub(crate) fn minor_units(self, decimals: u32) -> Option<u64> {
        let factor = 10_u64.pow(decimals);
        match self.0 {
            Repr::Whole(value) => u64::try_from(value).ok()?.checked_mul(factor),
            Repr::Decimal(value) => {
                if !value.is_finite() || value < 0.0 {
                    return None;
                }
                let factor = factor as f64;
                let scaled = value * factor;
                let rounded = scaled.round();
                if (scaled - rounded).abs() > 1e-6 && rounded / factor != value {
                    return None;
                }
                (rounded <= MAX_EXACT_FLOAT).then_some(rounded as u64)
            }
        }
    }
}

macro_rules! whole_amount {
    ($($t:ty),*) => {$(
        impl From<$t> for Amount {
            fn from(value: $t) -> Self {
                Self(Repr::Whole(i128::from(value)))
            }
        }
    )*};
}
whole_amount!(i8, i16, i32, i64, u8, u16, u32, u64);

impl From<f64> for Amount {
    fn from(value: f64) -> Self {
        Self::new(value)
    }
}
