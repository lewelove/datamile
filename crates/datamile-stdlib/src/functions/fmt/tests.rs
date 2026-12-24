//! `d.fmt` behaviour: duration and byte strings.

use crate::tests::lua;

/// Durations render as `M:SS` below an hour and `H:MM:SS` above it.
#[test]
fn duration_formats_each_boundary() {
    let lua = lua();

    let cases = [
        (0, "0:00"),
        (999, "0:00"),
        (59_999, "0:59"),
        (60_000, "1:00"),
        (180_000, "3:00"),
        (3_600_000, "1:00:00"),
        (3_723_000, "1:02:03"),
        (36_000_000, "10:00:00"),
    ];

    for (ms, expected) in cases {
        let got: String = lua
            .load(format!("return d.fmt.duration({ms})"))
            .eval()
            .expect("format the duration");
        assert_eq!(got, expected, "ms {ms}");
    }
}

/// Negative, non-finite and non-numeric durations fail instead of formatting
/// nonsense such as `-1:59`.
#[test]
fn duration_rejects_invalid_input() {
    let lua = lua();

    for code in [
        "return d.fmt.duration(-1)",
        "return d.fmt.duration(0/0)",
        "return d.fmt.duration(math.huge)",
        "return d.fmt.duration(-math.huge)",
        "return d.fmt.duration('1000')",
    ] {
        assert!(lua.load(code).eval::<String>().is_err(), "{code} must fail");
    }
}

/// Bytes stay whole below a kilobyte and get one decimal above it.
#[test]
fn bytes_formats_each_unit() {
    let lua = lua();

    let cases: [(i64, &str); 8] = [
        (0, "0 B"),
        (512, "512 B"),
        (1023, "1023 B"),
        (1024, "1.0 KB"),
        (1536, "1.5 KB"),
        (1_572_864, "1.5 MB"),
        (1_073_741_824, "1.0 GB"),
        (1_099_511_627_776, "1.0 TB"),
    ];

    for (n, expected) in cases {
        let got: String = lua
            .load(format!("return d.fmt.bytes({n})"))
            .eval()
            .expect("format the byte count");
        assert_eq!(got, expected, "n {n}");
    }
}

/// Fractional byte counts below one kilobyte round to the nearest byte.
///
/// This catches a `%d` format that truncates 1023.6 to 1023 B instead of
/// rounding it to 1024 B.
#[test]
fn bytes_rounds_fractional_values_below_a_kilobyte() {
    let lua = lua();

    for (input, expected) in [("1023.4", "1023 B"), ("1023.6", "1024 B")] {
        let got: String = lua
            .load(format!("return d.fmt.bytes({input})"))
            .eval()
            .expect("format the fractional byte count");
        assert_eq!(got, expected, "input {input}");
    }
}

/// Negative, non-finite and non-numeric byte counts fail loudly.
#[test]
fn bytes_rejects_invalid_input() {
    let lua = lua();

    for code in [
        "return d.fmt.bytes(-1)",
        "return d.fmt.bytes(0/0)",
        "return d.fmt.bytes(math.huge)",
        "return d.fmt.bytes(nil)",
    ] {
        assert!(lua.load(code).eval::<String>().is_err(), "{code} must fail");
    }
}
