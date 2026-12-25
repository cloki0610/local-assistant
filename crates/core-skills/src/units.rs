//! Unit conversion.

/// Kind, how many base units one of it is, and its names.
const UNITS: &[(&str, f64, &[&str])] = &[
    ("length", 0.001, &["mm", "millimetre", "millimeter"]),
    ("length", 0.01, &["cm", "centimetre", "centimeter"]),
    ("length", 1.0, &["m", "metre", "meter"]),
    ("length", 1000.0, &["km", "kilometre", "kilometer"]),
    ("length", 0.0254, &["in", "inch", "inches"]),
    ("length", 0.3048, &["ft", "foot", "feet"]),
    ("length", 0.9144, &["yd", "yard"]),
    ("length", 1609.344, &["mi", "mile"]),
    ("mass", 0.001, &["mg", "milligram"]),
    ("mass", 1.0, &["g", "gram"]),
    ("mass", 1000.0, &["kg", "kilogram", "kilo"]),
    ("mass", 1_000_000.0, &["t", "tonne", "metric ton"]),
    ("mass", 28.349523125, &["oz", "ounce"]),
    ("mass", 453.59237, &["lb", "pound"]),
    ("mass", 6350.29318, &["st", "stone"]),
    ("volume", 0.001, &["ml", "millilitre", "milliliter"]),
    ("volume", 1.0, &["l", "litre", "liter"]),
    ("volume", 0.00492892159375, &["tsp", "teaspoon"]),
    ("volume", 0.01478676478125, &["tbsp", "tablespoon"]),
    ("volume", 0.2365882365, &["cup"]),
    ("volume", 0.0295735295625, &["fl oz", "fluid ounce"]),
    ("volume", 0.56826125, &["pint", "uk pint"]),
    ("volume", 0.473176473, &["us pint"]),
    ("volume", 4.54609, &["uk gallon"]),
    ("volume", 3.785411784, &["gallon", "gal", "us gallon"]),
    ("speed", 1.0, &["m/s", "metres per second", "meters per second"]),
    ("speed", 1.0 / 3.6, &["km/h", "kmh", "kph", "kilometres per hour", "kilometers per hour"]),
    ("speed", 0.44704, &["mph", "miles per hour"]),
    ("speed", 1852.0 / 3600.0, &["knot", "kn"]),
    ("data", 1.0, &["b", "byte"]),
    ("data", 1e3, &["kb", "kilobyte"]),
    ("data", 1e6, &["mb", "megabyte"]),
    ("data", 1e9, &["gb", "gigabyte"]),
    ("data", 1e12, &["tb", "terabyte"]),
    ("data", 1024.0, &["kib"]),
    ("data", 1_048_576.0, &["mib"]),
    ("data", 1_073_741_824.0, &["gib"]),
];

pub fn convert(value: f64, from: &str, to: &str) -> Result<f64, String> {
    if let (Some(from), Some(to)) = (Temperature::find(from), Temperature::find(to)) {
        return Ok(to.write(from.read(value)));
    }
    let (from_kind, from_size) = find(from)?;
    let (to_kind, to_size) = find(to)?;
    if from_kind != to_kind {
        return Err(format!("{from} is a {from_kind} and {to} is a {to_kind}, so they can’t be converted."));
    }
    Ok(value * from_size / to_size)
}

fn find(unit: &str) -> Result<(&'static str, f64), String> {
    let name = tidy(unit);
    let singular = name.strip_suffix('s').unwrap_or(&name);
    // The full name first: "lbs" is "lb", but "m/s" is not "m/".
    [name.as_str(), singular]
        .iter()
        .find_map(|n| UNITS.iter().find(|(_, _, names)| names.contains(n)))
        .map(|(kind, size, _)| (*kind, *size))
        .ok_or_else(|| format!("{unit} isn’t a unit this tool knows."))
}

fn tidy(unit: &str) -> String {
    unit.trim().trim_end_matches('.').to_lowercase().replace('_', " ")
}

enum Temperature {
    Celsius,
    Fahrenheit,
    Kelvin,
}

impl Temperature {
    fn find(unit: &str) -> Option<Self> {
        match tidy(unit).trim_start_matches("degrees").trim_start_matches(['°', ' ']) {
            "c" | "celsius" => Some(Self::Celsius),
            "f" | "fahrenheit" => Some(Self::Fahrenheit),
            "k" | "kelvin" => Some(Self::Kelvin),
            _ => None,
        }
    }

    /// To Celsius.
    fn read(self, value: f64) -> f64 {
        match self {
            Self::Celsius => value,
            Self::Fahrenheit => (value - 32.0) * 5.0 / 9.0,
            Self::Kelvin => value - 273.15,
        }
    }

    /// From Celsius.
    fn write(self, celsius: f64) -> f64 {
        match self {
            Self::Celsius => celsius,
            Self::Fahrenheit => celsius * 9.0 / 5.0 + 32.0,
            Self::Kelvin => celsius + 273.15,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_conversions() {
        for (value, from, to, answer) in [
            (42.0, "km", "miles", 26.0976),
            (10.0, "lbs", "kg", 4.5359),
            (100.0, "°C", "Fahrenheit", 212.0),
            (0.0, "kelvin", "celsius", -273.15),
            (212.0, "degrees f", "°C", 100.0),
            (20.0, "C", "K", 293.15),
            (36.0, "km/h", "m/s", 10.0),
            (5.0, "Feet", "cm", 152.4),
            (2.0, "cups", "ml", 473.1765),
            (1.0, "GB", "MB", 1000.0),
        ] {
            let got = convert(value, from, to).unwrap();
            assert!((got - answer).abs() < 0.001, "{value} {from} to {to}: {got}");
        }
    }

    #[test]
    fn mismatched_and_unknown_units_are_errors() {
        assert!(convert(1.0, "kg", "km").is_err());
        assert!(convert(1.0, "celsius", "km").is_err());
        assert!(convert(1.0, "smoots", "m").is_err());
    }

    #[test]
    fn no_name_is_listed_twice() {
        let mut names = UNITS.iter().flat_map(|(_, _, n)| n.iter()).collect::<Vec<_>>();
        let count = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), count);
    }
}
