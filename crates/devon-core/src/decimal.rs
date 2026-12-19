//! Exact decimal numbers and what money needs: a currency and rounding.
//!
//! Everything here is exact integer work, so every language can give
//! the same results.

use std::{cmp::Ordering, fmt, str::FromStr};

/// The number `units / 10^scale`. It has one form only: no zeros at the
/// end of the fraction. So equal numbers have equal bytes and hashes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Decimal {
    units: i128,
    scale: u8,
}

/// The longest fraction, in digits.
pub const MAX_SCALE: u8 = 38;

impl Decimal {
    /// `None` if the fraction is longer than `MAX_SCALE` digits.
    pub fn new(units: i128, scale: u8) -> Option<Self> {
        Some(Self::normal(units, scale)).filter(|d| d.scale <= MAX_SCALE)
    }

    /// Cut the zeros at the end of the fraction.
    pub(crate) fn normal(mut units: i128, mut scale: u8) -> Self {
        while scale > 0 && units % 10 == 0 {
            (units, scale) = (units / 10, scale - 1);
        }
        Self { units, scale }
    }

    pub fn units(self) -> i128 {
        self.units
    }

    pub fn scale(self) -> u8 {
        self.scale
    }

    /// The units of the same number with a longer fraction.
    pub(crate) fn raised(self, scale: u8) -> Option<i128> {
        let factor = 10i128.checked_pow(scale.checked_sub(self.scale)?.into())?;
        self.units.checked_mul(factor)
    }

    /// `None` if the result does not fit.
    pub fn checked_add(self, other: Self) -> Option<Self> {
        let scale = self.scale.max(other.scale);
        let units = self.raised(scale)?.checked_add(other.raised(scale)?)?;
        Self::new(units, scale)
    }

    /// `None` if the result does not fit.
    pub fn checked_sub(self, other: Self) -> Option<Self> {
        let scale = self.scale.max(other.scale);
        let units = self.raised(scale)?.checked_sub(other.raised(scale)?)?;
        Self::new(units, scale)
    }

    /// `None` if the result does not fit.
    pub fn checked_mul(self, other: Self) -> Option<Self> {
        Self::new(
            self.units.checked_mul(other.units)?,
            self.scale + other.scale,
        )
    }

    /// Keep `places` digits of the fraction.
    pub fn round(self, places: u8, mode: Rounding) -> Self {
        if self.scale <= places {
            return self;
        }
        let unit = 10i128.pow((self.scale - places).into());
        let whole = divide(self.units, unit, mode).expect("a smaller number fits");
        Self::normal(whole, places)
    }

    /// `self / other` with `places` digits of fraction. Both sides are
    /// made whole numbers first; `None` if one of them does not fit, if
    /// `other` is zero or if the result does not fit.
    pub fn checked_div(self, other: Self, places: u8, mode: Rounding) -> Option<Self> {
        let shift = i32::from(places) + i32::from(other.scale) - i32::from(self.scale);
        let ten = 10i128.checked_pow(shift.unsigned_abs())?;
        let (n, d) = match shift >= 0 {
            true => (self.units.checked_mul(ten)?, other.units),
            false => (self.units, other.units.checked_mul(ten)?),
        };
        Self::new(divide(n, d, mode)?, places)
    }
}

/// `n / d` as a whole number, rounded with `mode`. `None` if `d` is zero
/// or the result does not fit.
pub fn divide(n: i128, d: i128, mode: Rounding) -> Option<i128> {
    let whole = n.checked_div(d)?;
    let (rest, unit) = ((n % d).unsigned_abs(), d.unsigned_abs());
    // Compare the cut part with one half, without overflow.
    let up = match (mode, rest.cmp(&(unit - rest))) {
        (Rounding::Down, _) | (_, Ordering::Less) => false,
        (Rounding::HalfEven, Ordering::Equal) => whole % 2 != 0,
        _ => true,
    };
    let sign = if (n < 0) == (d < 0) { 1 } else { -1 };
    whole.checked_add(if up { sign } else { 0 })
}

impl Ord for Decimal {
    fn cmp(&self, other: &Self) -> Ordering {
        let scale = self.scale.max(other.scale);
        match (self.raised(scale), other.raised(scale)) {
            (Some(a), Some(b)) => a.cmp(&b),
            // A number that does not fit is further from zero than the other.
            (None, _) => self.units.cmp(&0),
            (_, None) => 0.cmp(&other.units),
        }
    }
}

impl PartialOrd for Decimal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Written as `12.5`, `-0.05` or `7`: digits, with a point if needed.
impl FromStr for Decimal {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        const BAD: &str = "a decimal is digits with a point inside, like -12.50";
        let digits = text.strip_prefix('-').unwrap_or(text);
        let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
        let is_number = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
        let cut = whole.is_empty() || fraction.is_empty() && digits.contains('.');
        if cut || !is_number(whole) || !is_number(fraction) {
            return Err(BAD);
        }
        let scale = u8::try_from(fraction.len()).map_err(|_| BAD)?;
        let units: i128 = format!("{whole}{fraction}").parse().map_err(|_| BAD)?;
        let units = if digits.len() < text.len() {
            -units
        } else {
            units
        };
        Self::new(units, scale).ok_or(BAD)
    }
}

impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let scale = usize::from(self.scale);
        let digits = format!("{:0>1$}", self.units.unsigned_abs(), scale + 1);
        let (whole, fraction) = digits.split_at(digits.len() - scale);
        let (sign, point) = (
            if self.units < 0 { "-" } else { "" },
            if scale > 0 { "." } else { "" },
        );
        write!(f, "{sign}{whole}{point}{fraction}")
    }
}

/// What to do with the digits that are cut.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Rounding {
    /// To the nearest; a half goes to the even digit. Usual for money.
    HalfEven,
    /// To the nearest; a half goes away from zero.
    HalfUp,
    /// Toward zero: just cut.
    Down,
}

impl Rounding {
    pub const ALL: [(Self, &str); 3] = [
        (Self::HalfEven, "half_even"),
        (Self::HalfUp, "half_up"),
        (Self::Down, "down"),
    ];
}

impl FromStr for Rounding {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let found = Self::ALL.iter().find(|(_, name)| *name == text);
        found
            .map(|(mode, _)| *mode)
            .ok_or("rounding is half_even, half_up or down")
    }
}

impl fmt::Display for Rounding {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(Self::ALL[*self as usize].1)
    }
}

/// A currency code: three capital letters, like `USD`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Currency([u8; 3]);

impl Currency {
    pub fn new(code: [u8; 3]) -> Option<Self> {
        code.iter()
            .all(u8::is_ascii_uppercase)
            .then_some(Self(code))
    }

    pub fn code(self) -> [u8; 3] {
        self.0
    }
}

impl FromStr for Currency {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let code = text.as_bytes().try_into().ok().and_then(Self::new);
        code.ok_or("a currency is three capital letters, like USD")
    }
}

impl fmt::Display for Currency {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.0
            .iter()
            .try_for_each(|byte| write!(f, "{}", char::from(*byte)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn d(text: &str) -> Decimal {
        text.parse().unwrap()
    }

    #[test]
    fn a_decimal_has_one_form() {
        assert_eq!(d("12.50"), d("12.5"));
        assert_eq!(d("12.50").to_string(), "12.5");
        assert_eq!((d("7.000").units(), d("7.000").scale()), (7, 0));
        assert_eq!(d("-0.0"), d("0"));
        assert_eq!(Decimal::new(1500, 3), Decimal::new(15, 1));
        assert_eq!(Decimal::new(1, 39), None);
        assert_eq!(Decimal::new(10, 39), Decimal::new(1, 38));
    }

    #[test]
    fn decimals_are_read_and_printed_as_plain_digits() {
        for text in [
            "0",
            "7",
            "-7",
            "0.05",
            "-0.05",
            "123456789.000000001",
            "0.00000000000000000000000000000000000001",
        ] {
            assert_eq!(d(text).to_string(), text);
        }
        assert_eq!(d("007.10").to_string(), "7.1");
        let bad = [
            "",
            "-",
            ".",
            ".5",
            "5.",
            "1e3",
            "+1",
            "1,5",
            "--1",
            "1.2.3",
            " 1",
            "١",
            "1.000000000000000000000000000000000000001",
        ];
        for text in bad {
            assert!(text.parse::<Decimal>().is_err(), "{text}");
        }
        assert!("9".repeat(40).parse::<Decimal>().is_err());
        assert_eq!(d(&"9".repeat(38)).units(), 10i128.pow(38) - 1);
    }

    #[test]
    fn sums_and_products_are_exact() {
        assert_eq!(d("0.1").checked_add(d("0.2")), Some(d("0.3")));
        assert_eq!(d("1.25").checked_add(d("-1.25")), Some(d("0")));
        assert_eq!(d("0.1").checked_sub(d("0.25")), Some(d("-0.15")));
        let min = Decimal::new(i128::MIN, 0).unwrap();
        assert_eq!(d("-1").checked_sub(min), Decimal::new(i128::MAX, 0));
        assert_eq!(d("1").checked_sub(min), None);
        assert_eq!(d("19.99").checked_mul(d("3")), Some(d("59.97")));
        assert_eq!(d("0.5").checked_mul(d("0.5")), Some(d("0.25")));
        assert_eq!(d("-1.5").checked_mul(d("2")), Some(d("-3")));
        let big = Decimal::new(i128::MAX, 0).unwrap();
        assert_eq!(big.checked_add(d("1")), None);
        assert_eq!(big.checked_add(d("0.1")), None);
        assert_eq!(big.checked_mul(d("2")), None);
        let small = Decimal::new(1, 20).unwrap();
        assert_eq!(
            small.checked_mul(small),
            None,
            "40 digits of fraction do not fit"
        );
    }

    #[test]
    fn division_rounds_to_the_places_asked() {
        let div = |a: &str, b: &str, places, mode: &str| {
            d(a).checked_div(d(b), places, mode.parse().unwrap())
        };
        assert_eq!(div("1", "3", 4, "half_even"), Some(d("0.3333")));
        assert_eq!(div("2", "3", 2, "down"), Some(d("0.66")));
        assert_eq!(div("2", "3", 2, "half_up"), Some(d("0.67")));
        assert_eq!(div("-2", "3", 2, "half_up"), Some(d("-0.67")));
        assert_eq!(div("2.5", "1", 0, "half_even"), Some(d("2")));
        assert_eq!(div("2.5", "-1", 0, "half_even"), Some(d("-2")));
        assert_eq!(div("3.5", "1", 0, "half_even"), Some(d("4")));
        assert_eq!(div("0.125", "0.5", 1, "half_up"), Some(d("0.3")));
        assert_eq!(div("100", "0.04", 0, "down"), Some(d("2500")));
        assert_eq!(div("1", "0", 2, "down"), None, "division by zero");
        assert_eq!(div("1", "3", 39, "down"), None, "10^39 does not fit");
        let big = Decimal::new(i128::MAX, 0).unwrap();
        assert_eq!(big.checked_div(d("0.5"), 0, Rounding::Down), None);
        let min = Decimal::new(i128::MIN, 0).unwrap();
        assert_eq!(min.checked_div(d("-1"), 0, Rounding::Down), None);
        assert_eq!(divide(i128::MIN, -1, Rounding::Down), None);
        assert_eq!(divide(i128::MIN, 2, Rounding::Down), Some(i128::MIN / 2));
        assert_eq!(divide(7, -2, Rounding::HalfEven), Some(-4));
        assert_eq!(divide(-7, 2, Rounding::Down), Some(-3));
    }

    #[test]
    fn decimals_are_compared_by_value() {
        assert!(d("1.5") < d("1.51"));
        assert!(d("-2") < d("-1.999"));
        assert!(d("10") > d("9.99999"));
        let (big, small) = (
            Decimal::new(i128::MAX, 0).unwrap(),
            Decimal::new(1, 38).unwrap(),
        );
        assert!(big > small && small < big);
        assert!(Decimal::new(i128::MIN, 0).unwrap() < small);
    }

    #[test]
    fn rounding_follows_the_mode() {
        use Rounding::*;
        let cases = [
            ("2.5", 0, "2", "3", "2"),
            ("3.5", 0, "4", "4", "3"),
            ("-2.5", 0, "-2", "-3", "-2"),
            ("-3.5", 0, "-4", "-4", "-3"),
            ("2.125", 2, "2.12", "2.13", "2.12"),
            ("2.135", 2, "2.14", "2.14", "2.13"),
            ("2.1251", 2, "2.13", "2.13", "2.12"),
            ("2.1249", 2, "2.12", "2.12", "2.12"),
            ("0.999", 2, "1", "1", "0.99"),
            ("-0.004", 2, "0", "0", "0"),
            ("7.1", 2, "7.1", "7.1", "7.1"),
        ];
        for (number, places, half_even, half_up, down) in cases {
            let rounded =
                [HalfEven, HalfUp, Down].map(|mode| d(number).round(places, mode).to_string());
            assert_eq!(rounded, [half_even, half_up, down], "{number}");
        }
        let long = d("0.50000000000000000000000000000000000001");
        assert_eq!(long.round(0, HalfEven), d("1"), "a little more than a half");
    }

    #[test]
    fn rounding_modes_and_currencies_have_text_forms() {
        for (mode, name) in Rounding::ALL {
            assert_eq!((mode.to_string().as_str(), name.parse()), (name, Ok(mode)));
        }
        assert!("up".parse::<Rounding>().is_err());
        assert_eq!("USD".parse::<Currency>().unwrap().to_string(), "USD");
        for bad in ["usd", "US", "USDT", "U$D", "ЮСД", ""] {
            assert!(bad.parse::<Currency>().is_err(), "{bad}");
        }
        assert_eq!(Currency::new(*b"eur"), None);
    }

    fn decimal() -> impl Strategy<Value = Decimal> {
        (any::<i64>(), 0..=12u8)
            .prop_map(|(units, scale)| Decimal::new(units.into(), scale).unwrap())
    }

    proptest! {
        #[test]
        fn text_gives_the_same_decimal_back(a in decimal()) {
            prop_assert_eq!(a.to_string().parse(), Ok(a));
        }

        #[test]
        fn the_order_of_inputs_does_not_matter(a in decimal(), b in decimal()) {
            prop_assert_eq!(a.checked_add(b), b.checked_add(a));
            prop_assert_eq!(a.checked_mul(b), b.checked_mul(a));
            prop_assert_eq!(a.cmp(&b), b.cmp(&a).reverse());
        }

        #[test]
        fn a_rounded_number_is_near_and_short(a in decimal(), places in 0..6u8) {
            for (mode, _) in Rounding::ALL {
                let rounded = a.round(places, mode);
                prop_assert!(rounded.scale() <= places.max(a.scale()));
                let step = Decimal::new(1, places).unwrap();
                let low = rounded.checked_add(Decimal::new(-1, places).unwrap()).unwrap();
                prop_assert!(low < a && a < rounded.checked_add(step).unwrap());
            }
        }
    }
}
