use super::*;

/// Unixタイムスタンプをローカル日時文字列へ変換する
fn format_timestamp(timestamp: i64) -> Option<String> {
    moment_from_unix(timestamp).and_then(|moment| format_moment(moment, OutputStyle::Local))
}

/// 日時文字列を Unixタイムスタンプ (秒またはミリ秒) へ変換する
fn parse_timestamp(input: &str) -> Option<i64> {
    parse_datetime(input).map(Moment::timestamp)
}

/// 有効な Unix タイムスタンプをローカル日時文字列に変換できるようにすること
#[test]
fn test_to_datetime_string_success() {
    let timestamp = 1_672_531_200;
    let expected = format_timestamp(timestamp).expect("タイムスタンプ変換に失敗");
    assert_eq!(to_datetime_string("1672531200"), expected);
}

/// ミリ秒 (13 桁) のタイムスタンプはミリ秒を保って変換すること
#[test]
fn test_to_datetime_string_millis() {
    let output = to_datetime_string("1700000000123");
    assert_eq!(
        output,
        format_timestamp(1_700_000_000_123).expect("タイムスタンプ変換に失敗")
    );
    assert!(output.ends_with(".123"), "output={output}");
    // ミリ秒が 0 でも小数点以下 3 桁を付ける
    assert!(to_datetime_string("1700000000000").ends_with(".000"));
    // 負のミリ秒も小数点以下を正の値で表す
    assert!(to_datetime_string("-1700000000001").ends_with(".999"));
    // 秒の最大桁 (10 桁) は秒のまま扱う
    assert_eq!(
        to_datetime_string("9999999999"),
        format_timestamp(9_999_999_999).expect("タイムスタンプ変換に失敗")
    );
}

/// 不正なタイムスタンプは元の文字列を返すようにすること
#[test]
fn test_to_datetime_string_invalid() {
    assert_eq!(to_datetime_string("invalid_timestamp"), "invalid_timestamp");
    assert!(matches!(
        to_datetime_string("invalid_timestamp"),
        Cow::Borrowed(_)
    ));
}

/// 複数行のタイムスタンプを行ごとに変換し、変換できない行と改行コードを保つようにすること
#[test]
fn test_to_datetime_string_multiline() {
    let first = format_timestamp(1_672_531_200).expect("タイムスタンプ変換に失敗");
    let second = format_timestamp(1_700_000_000_123).expect("タイムスタンプ変換に失敗");
    assert_eq!(
        to_datetime_string("1672531200\r\nmemo\n\n  1700000000123  \n"),
        format!("{first}\r\nmemo\n\n{second}\n")
    );
}

/// ローカル日時文字列を Unix タイムスタンプに変換できるようにすること
#[test]
fn test_to_unix_timestamp_success() {
    let sample = format_timestamp(1_672_531_200).expect("タイムスタンプ変換に失敗");
    let expected = parse_timestamp(&sample)
        .expect("日時パースに失敗")
        .to_string();

    assert_eq!(to_unix_timestamp(&sample), expected);
}

/// 不正な日時文字列は元の文字列を返すようにすること
#[test]
fn test_to_unix_timestamp_invalid() {
    for input in [
        "not-a-datetime",
        "2024-13-01 00:00:00",
        "2024-01-01 25:00:00",
        "24-1-5",
        "2024-01-01 10:00:00 +25:00",
        "2024-01-01 10:00:00 +09:60",
        "2024-01-01T10:00:00.",
        "2024-01/01",
        "1672531200",
        "",
    ] {
        let output = to_unix_timestamp(input);
        assert_eq!(output, input);
        assert!(matches!(output, Cow::Borrowed(_)), "input={input}");
    }
}

/// ローカルタイムゾーンでタイムスタンプと日時の往復変換が一致すること
#[test]
fn test_local_roundtrip() {
    let timestamp = 1_700_000_000_i64;
    let formatted = format_timestamp(timestamp).expect("タイムスタンプ変換に失敗");
    let parsed = parse_timestamp(&formatted).expect("日時パースに失敗");
    assert_eq!(parsed, timestamp);
}

/// ミリ秒のタイムスタンプも日時を経由して元の値に戻るようにすること
#[test]
fn test_local_roundtrip_millis() {
    for timestamp in ["1700000000123", "1700000000000", "-1700000000001"] {
        let datetime = to_datetime_string(timestamp);
        assert_eq!(to_unix_timestamp(&datetime), timestamp);
    }
}

/// ISO 8601 のタイムゾーン付き日時を UTC 基準のタイムスタンプに変換すること
#[test]
fn test_to_unix_timestamp_iso8601_offset() {
    // 2023-11-14T22:13:20Z
    for input in [
        "2023-11-14T22:13:20Z",
        "2023-11-14T22:13:20z",
        "2023-11-14T22:13:20+00:00",
        "2023-11-15T07:13:20+09:00",
        "2023-11-15 07:13:20 +0900",
        "2023-11-15T07:13:20+09",
        "2023-11-14T17:13:20-05:00",
        "2023/11/15 07:13:20+09:00",
    ] {
        assert_eq!(to_unix_timestamp(input), "1700000000", "input={input}");
    }
}

/// 小数点以下の秒を持つ日時はミリ秒のタイムスタンプに変換し、4 桁目以降を切り捨てるようにすること
#[test]
fn test_to_unix_timestamp_fraction() {
    assert_eq!(
        to_unix_timestamp("2023-11-14T22:13:20.123Z"),
        "1700000000123"
    );
    assert_eq!(
        to_unix_timestamp("2023-11-14T22:13:20.5+00:00"),
        "1700000000500"
    );
    assert_eq!(
        to_unix_timestamp("2023-11-14T22:13:20.123456789Z"),
        "1700000000123"
    );
    assert_eq!(
        to_unix_timestamp("2023-11-14T22:13:20.000Z"),
        "1700000000000"
    );
}

/// `T` 区切り・`/` 区切り・秒の省略・日付のみの入力をローカル日時として扱うようにすること
#[test]
fn test_to_unix_timestamp_flexible_local_formats() {
    let expected = parse_timestamp("2024-01-05 09:30:00").expect("日時パースに失敗");
    for input in [
        "2024-01-05T09:30:00",
        "2024-01-05t09:30:00",
        "2024/01/05 09:30:00",
        "2024/1/5 9:30:00",
        "2024-01-05 09:30",
        "  2024-01-05   09:30:00  ",
    ] {
        assert_eq!(
            to_unix_timestamp(input),
            expected.to_string(),
            "input={input}"
        );
    }

    let midnight = parse_timestamp("2024-01-05 00:00:00").expect("日時パースに失敗");
    assert_eq!(to_unix_timestamp("2024-01-05"), midnight.to_string());
    assert_eq!(to_unix_timestamp("2024/01/05"), midnight.to_string());
}

/// 複数行の日時を行ごとに変換し、変換できない行と改行コードを保つようにすること
#[test]
fn test_to_unix_timestamp_multiline() {
    assert_eq!(
        to_unix_timestamp("2023-11-14T22:13:20Z\r\nmemo\n2023-11-14T22:13:21.5Z\n"),
        "1700000000\r\nmemo\n1700000001500\n"
    );
}

/// UTC の日時文字列と ISO 8601 に変換し、ミリ秒を小数点以下 3 桁で保つようにすること
#[test]
fn test_timestamp_to_utc_formats() {
    assert_eq!(to_datetime_string_utc("1700000000"), "2023-11-14 22:13:20");
    assert_eq!(
        to_datetime_string_utc("1700000000123"),
        "2023-11-14 22:13:20.123"
    );
    assert_eq!(to_iso8601_utc("1700000000"), "2023-11-14T22:13:20Z");
    assert_eq!(to_iso8601_utc("1700000000123"), "2023-11-14T22:13:20.123Z");
    // 変換できない行と改行コードは保つ
    assert_eq!(
        to_iso8601_utc("1700000000\r\nmemo\n"),
        "2023-11-14T22:13:20Z\r\nmemo\n"
    );
}

/// ローカルタイムゾーンの ISO 8601 がオフセット付きで出力され、元の値に戻るようにすること
#[test]
fn test_to_iso8601_local() {
    for timestamp in ["1700000000", "1700000000123", "-1700000000001"] {
        let output = to_iso8601(timestamp);
        assert!(output.contains('T'), "output={output}");
        assert!(
            output.ends_with('Z') || output[output.len() - 6..].contains(['+', '-']),
            "output={output}"
        );
        assert_eq!(to_unix_timestamp(&output), timestamp);
    }
}

/// RFC 2822 に変換し、ミリ秒を切り捨てて秒の値に戻るようにすること
#[test]
fn test_to_rfc2822_roundtrip() {
    let output = to_rfc2822("1700000000");
    assert!(output.contains(", "), "output={output}");
    assert_eq!(to_unix_timestamp(&output), "1700000000");
    assert_eq!(to_rfc2822("1700000000123"), to_rfc2822("1700000000"));
    // 固定の入力はオフセットを加味した UTC 基準で戻す
    assert_eq!(
        to_unix_timestamp("Wed, 15 Nov 2023 07:13:20 +0900"),
        "1700000000"
    );
    assert_eq!(
        to_unix_timestamp("Tue, 14 Nov 2023 22:13:20 GMT"),
        "1700000000"
    );
}

/// 年が 0〜9999 の範囲外になる日時は RFC 2822 に変換せず、元の文字列を返すこと
///
/// 実在するローカルタイムゾーン (UTC-11〜UTC+14) のどれでも範囲外になる入力だけを使う
#[test]
fn test_to_rfc2822_out_of_range_year() {
    for input in ["-62167300000", "-99999999999", "9999-12-31 23:59:59-12:00"] {
        let output = to_rfc2822(input);
        assert_eq!(output, input);
        assert!(matches!(output, Cow::Borrowed(_)), "input={input}");
    }
    // 範囲外の行だけを残し、他の行は変換する
    assert_eq!(
        to_rfc2822("-62167300000\n1700000000"),
        format!("-62167300000\n{}", to_rfc2822("1700000000"))
    );
}

/// 和文形式に変換し、ミリ秒を切り捨てて秒の値に戻るようにすること
#[test]
fn test_timestamp_to_japanese_roundtrip() {
    let output = to_japanese_datetime("1700000000");
    assert!(
        output.contains('年') && output.ends_with('秒'),
        "output={output}"
    );
    assert_eq!(to_unix_timestamp(&output), "1700000000");
    assert_eq!(
        to_japanese_datetime("1700000000123"),
        to_japanese_datetime("1700000000")
    );
}

/// 和文形式は秒や時刻の省略を許し、ローカル日時として扱うようにすること
#[test]
fn test_to_unix_timestamp_japanese_flexible() {
    let expected = parse_timestamp("2024-01-05 09:30:00").expect("日時パースに失敗");
    for input in ["2024年1月5日 9時30分00秒", "2024年01月05日 09時30分"] {
        assert_eq!(
            to_unix_timestamp(input),
            expected.to_string(),
            "input={input}"
        );
    }
    let midnight = parse_timestamp("2024-01-05").expect("日時パースに失敗");
    assert_eq!(to_unix_timestamp("2024年1月5日"), midnight.to_string());
    for input in ["2024年13月5日", "2024年1月5日 25時00分", "2024年1月"] {
        assert_eq!(to_unix_timestamp(input), input, "input={input}");
    }
}

/// 和文形式は年が 4 桁でない日付を西暦とみなさず、元の文字列を返すこと
#[test]
fn test_japanese_requires_four_digit_year() {
    for input in [
        "23年11月15日",
        "２３年１１月１５日",
        "23年11月15日(水) 07時13分20秒",
        "5年11月15日 07:13",
        "023年11月15日",
    ] {
        let output = to_iso8601(input);
        assert_eq!(output, input);
        assert!(matches!(output, Cow::Borrowed(_)), "input={input}");
    }
}

/// 秒・ミリ秒・マイクロ秒・ナノ秒のタイムスタンプを桁数で判定し、ミリ秒より細かい桁を切り捨てるようにすること
#[test]
fn test_timestamp_unit_detection() {
    for (input, expected) in [
        ("1700000000", "2023-11-14 22:13:20"),
        ("1700000000123", "2023-11-14 22:13:20.123"),
        ("1700000000123456", "2023-11-14 22:13:20.123"),
        ("1700000000123456789", "2023-11-14 22:13:20.123"),
        ("1700000000.5", "2023-11-14 22:13:20.500"),
        ("-1700000000.5", "1916-02-18 01:46:39.500"),
        ("+1700000000", "2023-11-14 22:13:20"),
    ] {
        assert_eq!(to_datetime_string_utc(input), expected, "input={input}");
    }
    // マイクロ秒・ナノ秒を日時文字列にしてもミリ秒までの値に戻る
    assert_eq!(
        to_unix_timestamp(&to_datetime_string("1700000000123456")),
        "1700000000123"
    );
}

/// Excel のシリアル値を日付と時刻のローカル日時として変換すること
#[test]
fn test_excel_serial() {
    let date = parse_timestamp("2023-11-15").expect("日時パースに失敗");
    assert_eq!(to_unix_timestamp("45245.0"), date.to_string());

    // 小数部は時刻 (0.5 = 正午)
    let noon = parse_timestamp("2023-11-15 12:00:00").expect("日時パースに失敗");
    assert_eq!(to_unix_timestamp("45245.5"), noon.to_string());
    // 浮動小数点で書き出された値は最も近いミリ秒に丸める
    let afternoon = parse_timestamp("2023-11-15 14:30:00").expect("日時パースに失敗");
    assert_eq!(
        to_unix_timestamp("45245.604166666664"),
        afternoon.to_string()
    );

    // 日時文字列への変換でも同じ日時になる
    assert_eq!(to_datetime_string("45245.5"), "2023-11-15 12:00:00");

    // 範囲の端: 1900-03-01 と 9999-12-31
    assert_eq!(to_datetime_string("61.0"), "1900-03-01 00:00:00");
    assert_eq!(to_datetime_string("2958465.0"), "9999-12-31 00:00:00");
    // 整数だけの値は範囲内でも Unix タイムスタンプとして扱う
    assert_eq!(to_datetime_string_utc("45245"), "1970-01-01 12:34:05");
    assert_eq!(to_datetime_string_utc("2024"), "1970-01-01 00:33:44");
    assert_eq!(to_datetime_string_utc("61"), "1970-01-01 00:01:01");
    assert_eq!(to_datetime_string_utc("2958465"), "1970-02-04 05:47:45");
    // 範囲外の小数は Unix タイムスタンプのまま扱う
    assert_eq!(to_datetime_string_utc("60.0"), "1970-01-01 00:01:00.000");
}

/// `(` が長く続く行でも短時間で終わり、元の文字列を返すこと
#[test]
fn test_to_datetime_string_many_parens() {
    let input = "(".repeat(400_000);
    let start = std::time::Instant::now();
    assert!(matches!(to_datetime_string(&input), Cow::Borrowed(_)));
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
}

/// 曜日付き・全角文字・ドット区切り・区切りなしの日時を変換すること
#[test]
fn test_normalized_and_compact_formats() {
    let date = parse_timestamp("2023-11-15").expect("日時パースに失敗");
    for input in [
        "2023年11月15日(水)",
        "2023年11月15日（水曜日）",
        "2023年11月15日 (水曜)",
        "２０２３年１１月１５日",
        "２０２３／１１／１５",
        "２０２３－１１－１５",
        "2023.11.15",
        "２０２３．１１．１５",
        "20231115",
        "２０２３１１１５",
        "令和5年11月15日(水)",
    ] {
        assert_eq!(to_unix_timestamp(input), date.to_string(), "input={input}");
    }
    let datetime = parse_timestamp("2023-11-15 07:13:20").expect("日時パースに失敗");
    for input in [
        "2023年11月15日(水) 07時13分20秒",
        "2023/11/15(水) 07:13:20",
        "２０２３年１１月１５日　０７：１３：２０",
        "2023.11.15 07:13:20",
        "20231115071320",
    ] {
        assert_eq!(
            to_unix_timestamp(input),
            datetime.to_string(),
            "input={input}"
        );
    }
    // 実在しない日付や曜日でない括弧は変換しない
    for input in ["20231315", "20230230", "2023年11月15日(あ)"] {
        assert_eq!(to_unix_timestamp(input), input, "input={input}");
    }
}

/// 和暦を元号名・略号・元年の表記から日時へ変換すること
#[test]
fn test_japanese_era() {
    let date = parse_timestamp("2023-11-15").expect("日時パースに失敗");
    let datetime = parse_timestamp("2023-11-15 07:13:20").expect("日時パースに失敗");
    for input in [
        "令和5年11月15日",
        "R5.11.15",
        "r5/11/15",
        "R5-11-15",
        "平成35年11月15日",
    ] {
        assert_eq!(to_unix_timestamp(input), date.to_string(), "input={input}");
    }
    for input in [
        "令和5年11月15日 07時13分20秒",
        "令和5年11月15日 07:13:20",
        "R5.11.15 07:13:20",
        "R5.11.15T07:13:20",
    ] {
        assert_eq!(
            to_unix_timestamp(input),
            datetime.to_string(),
            "input={input}"
        );
    }

    // 各元号の元年・最終年と元年の表記
    for (input, expected) in [
        ("令和元年5月1日", "2019-05-01"),
        ("H30.12.31", "2018-12-31"),
        ("昭和64年1月7日", "1989-01-07"),
        ("大正15年12月25日", "1926-12-25"),
        ("明治45年7月30日", "1912-07-30"),
        ("S45.11.25", "1970-11-25"),
    ] {
        assert_eq!(
            to_unix_timestamp(input),
            parse_timestamp(expected)
                .expect("日時パースに失敗")
                .to_string(),
            "input={input}"
        );
    }

    for input in [
        "令和0年1月1日",
        "令和年1月1日",
        "令和5年13月1日",
        "R5",
        "R5.11",
        "Hello",
        // バージョン番号・型番 (月日が 1 桁)
        "R4.3.1",
        "M1.2.3",
        // 元号の期間外
        "R1.04.30",
        "H31.05.01",
        "S64.01.08",
        "T15.12.25",
        "M45.07.30",
    ] {
        assert_eq!(to_unix_timestamp(input), input, "input={input}");
    }
}

/// 月名・米国式の日時をローカル日時として変換すること
#[test]
fn test_western_formats() {
    let date = parse_timestamp("2023-11-15").expect("日時パースに失敗");
    for input in [
        "Nov 15, 2023",
        "November 15, 2023",
        "nov 15 2023",
        "15 Nov 2023",
        "15 November 2023",
        "11/15/2023",
    ] {
        assert_eq!(to_unix_timestamp(input), date.to_string(), "input={input}");
    }

    let evening = parse_timestamp("2023-11-15 22:13:20").expect("日時パースに失敗");
    for input in [
        "Nov 15, 2023 22:13:20",
        "Nov 15, 2023, 10:13:20 PM",
        "15 Nov 2023 10:13:20 pm",
        "11/15/2023 22:13:20",
        "11/15/2023 10:13:20 PM",
    ] {
        assert_eq!(
            to_unix_timestamp(input),
            evening.to_string(),
            "input={input}"
        );
    }
    let minute = parse_timestamp("2023-11-15 07:13").expect("日時パースに失敗");
    assert_eq!(to_unix_timestamp("11/15/2023 7:13 AM"), minute.to_string());

    // 月が 13 以上・年が 4 桁でない・月名が不正な入力は変換しない
    for input in [
        "15/11/2023",
        "11/15/23",
        "Foo 15, 2023",
        "Nov 32, 2023",
        "Nov 15",
    ] {
        assert_eq!(to_unix_timestamp(input), input, "input={input}");
    }
}

/// どの入力形式でも、モードに応じた出力形式へ変換すること
#[test]
fn test_mixed_inputs_to_output_formats() {
    // 同じ時刻 (2023-11-14T22:13:20Z) を表す UTC 基準の入力
    for (input, expected) in [
        ("1700000000", "2023-11-14T22:13:20Z"),
        ("1700000000000", "2023-11-14T22:13:20.000Z"),
        ("1700000000000000", "2023-11-14T22:13:20.000Z"),
        ("2023-11-14T22:13:20Z", "2023-11-14T22:13:20Z"),
        ("2023-11-15T07:13:20+09:00", "2023-11-14T22:13:20Z"),
        ("Tue, 14 Nov 2023 22:13:20 GMT", "2023-11-14T22:13:20Z"),
    ] {
        assert_eq!(to_iso8601_utc(input), expected, "input={input}");
    }

    // 複数行に異なる形式が混在しても行ごとに判定し、変換できない行と改行コードを保つ
    assert_eq!(
        to_iso8601_utc(
            "1700000000

2023-11-15T07:13:21+09:00
memo
"
        ),
        "2023-11-14T22:13:20Z

2023-11-14T22:13:21Z
memo
"
    );
}
