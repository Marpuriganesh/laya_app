//! Command-line arguments. Hand-rolled because there are only five flags.

use std::path::PathBuf;

const USAGE: &str = "usage: brush_lab --brush X.kpp --stroke S.json --out DIR [--brushes DIR] [--patterns DIR]\n  \
     --brushes  folder of tip images (default resources/brushes, relative to the working directory)\n  \
     --patterns folder of texture patterns (default resources/patterns)";

#[derive(Debug, Clone, PartialEq)]
pub struct Args {
    pub brush: PathBuf,
    pub stroke: PathBuf,
    pub out: PathBuf,
    pub brushes: PathBuf,
    pub patterns: PathBuf,
}

/// Parses `args` (without the program name). Every flag takes exactly one value.
pub fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<Args, String> {
    let mut brush = None;
    let mut stroke = None;
    let mut out = None;
    let mut brushes = None;
    let mut patterns = None;
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        let value = iter.next().ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))?;
        match flag.as_str() {
            "--brush" => brush = Some(PathBuf::from(value)),
            "--stroke" => stroke = Some(PathBuf::from(value)),
            "--out" => out = Some(PathBuf::from(value)),
            "--brushes" => brushes = Some(PathBuf::from(value)),
            "--patterns" => patterns = Some(PathBuf::from(value)),
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
    }
    let missing = |name: &str| format!("missing {name}\n{USAGE}");
    Ok(Args {
        brush: brush.ok_or_else(|| missing("--brush"))?,
        stroke: stroke.ok_or_else(|| missing("--stroke"))?,
        out: out.ok_or_else(|| missing("--out"))?,
        brushes: brushes.unwrap_or_else(|| PathBuf::from("resources/brushes")),
        patterns: patterns.unwrap_or_else(|| PathBuf::from("resources/patterns")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn required_flags_and_defaults() {
        let args = parse_args(strings(&["--brush", "a.kpp", "--stroke", "s.json", "--out", "/tmp/x"])).unwrap();
        assert_eq!(args.brush, PathBuf::from("a.kpp"));
        assert_eq!(args.brushes, PathBuf::from("resources/brushes"));
        assert_eq!(args.patterns, PathBuf::from("resources/patterns"));
    }

    #[test]
    fn missing_required_flag_is_an_error() {
        let error = parse_args(strings(&["--brush", "a.kpp", "--out", "x"])).unwrap_err();
        assert!(error.contains("missing --stroke"), "{error}");
    }

    #[test]
    fn flag_without_value_and_unknown_flag_are_errors() {
        assert!(parse_args(strings(&["--brush"])).unwrap_err().contains("needs a value"));
        assert!(parse_args(strings(&["--colour", "x"])).unwrap_err().contains("unknown argument"));
    }
}
