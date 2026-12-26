use super::*;

// 失敗時は元の文字列を返す形で検証できるよう、変換関数を包む
// 失敗の理由は `rejects_with_failure_reason` で検証する
fn format_json(text: &str) -> Cow<'_, str> {
    super::format_json(text).unwrap_or(Cow::Borrowed(text))
}

fn format_json_preserve_order(text: &str) -> Cow<'_, str> {
    super::format_json_preserve_order(text).unwrap_or(Cow::Borrowed(text))
}

fn json_to_yaml(text: &str) -> Cow<'_, str> {
    super::json_to_yaml(text).unwrap_or(Cow::Borrowed(text))
}

fn json_to_yaml_preserve_order(text: &str) -> Cow<'_, str> {
    super::json_to_yaml_preserve_order(text).unwrap_or(Cow::Borrowed(text))
}

/// 引用符を付ける語が大量にあっても YAML 化が線形時間で終わり、全てに引用符が付くこと
#[test]
fn json_to_yaml_quotes_many_dates_quickly() {
    let items: Vec<String> = (0..32_000)
        .map(|i| format!("\"2024-01-{:02}-{i}\"", i % 28 + 1))
        .chain((0..32_000).map(|i| format!("\"2024-{:02}-{:02}\"", i % 12 + 1, i % 28 + 1)))
        .collect();
    let input = format!("[{}]", items.join(","));
    let start = std::time::Instant::now();
    let output = json_to_yaml(&input);
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
    assert!(output.contains("- '2024-01-01'"));
    assert!(!output.contains("__clip_refiner_yaml11_"));
}

/// マージキー `<<` と value タグ `=` は、キーでも値でも引用符を付けること
#[test]
fn json_to_yaml_quotes_merge_key_and_value_tag() {
    let input = r#"{"<<":{"a":1},"b":"=","=":"<<"}"#;
    let expected = "'<<':\n  a: 1\n'=': '<<'\nb: '='\n";
    assert_eq!(json_to_yaml(input), expected);
    let expected = "'<<':\n  a: 1\nb: '='\n'=': '<<'\n";
    assert_eq!(json_to_yaml_preserve_order(input), expected);
}

/// `_` で終わる語が他の置き換え語と衝突しても、それぞれ元の語に戻ること
#[test]
fn json_to_yaml_restores_words_ending_with_underscore() {
    let input = r#"["1_","1__","1___","1_0"]"#;
    let expected = "- '1_'\n- '1__'\n- '1___'\n- '1_0'\n";
    assert_eq!(json_to_yaml(input), expected);
    assert_eq!(json_to_yaml_preserve_order(input), expected);
}

/// 指数部を持つ `_` 区切りの浮動小数点にも引用符を付けること
#[test]
fn json_to_yaml_quotes_underscore_floats_with_exponent() {
    let input = r#"["685_230.15e+03","1_0.5E-2","1_0e3","1_0.5e3"]"#;
    // 指数に符号が無い、または小数点が無いものは YAML 1.1 でも数値ではない
    let output = json_to_yaml(input);
    assert!(output.contains("- '685_230.15e+03'\n"), "{output}");
    assert!(output.contains("- '1_0.5E-2'\n"), "{output}");
    assert!(output.contains("- 1_0e3\n"), "{output}");
    assert!(output.contains("- 1_0.5e3\n"), "{output}");
}

/// 有効な JSON を整形できるようにすること
#[test]
fn test_format_json_valid() {
    let input = r#"{"b":1,"a":2}"#;
    let output = format_json(input);
    assert!(output.contains("\"a\": 2"));
}

/// 不正な JSON は元の文字列を返すようにすること
#[test]
fn test_format_json_invalid() {
    let input = r#"{"a":1,"b":}"#;
    assert_eq!(format_json(input), input);
}

/// キー順序保持の整形: 元の順序が維持されるようにすること
#[test]
fn test_format_json_preserve_order() {
    let input = r#"{"z":1,"a":2,"m":3}"#;
    let output = format_json_preserve_order(input);
    let z_pos = output.find("\"z\"").unwrap();
    let a_pos = output.find("\"a\"").unwrap();
    let m_pos = output.find("\"m\"").unwrap();
    assert!(z_pos < a_pos && a_pos < m_pos, "キー順序が保持されていない");
}

/// キー順序ソートの整形: キーが辞書順になるようにすること
#[test]
fn test_format_json_unordered_sorts_keys() {
    let input = r#"{"z":1,"a":2}"#;
    let output = format_json(input);
    let a_pos = output.find("\"a\"").unwrap();
    let z_pos = output.find("\"z\"").unwrap();
    assert!(a_pos < z_pos, "キーが辞書順に並んでいない");
}

/// 不正 JSON は `preserve_order` でも元の文字列を返すようにすること
#[test]
fn test_format_json_preserve_order_invalid() {
    let input = r#"{"a":1,}"#;
    assert_eq!(format_json_preserve_order(input), input);
}

/// 先頭に BOM が付いた JSON も整形・変換できるようにすること
#[test]
fn test_json_functions_ignore_leading_bom() {
    let input = "\u{FEFF}{\"b\":1,\"a\":2}";
    assert_eq!(format_json(input), "{\n  \"a\": 2,\n  \"b\": 1\n}");
    assert_eq!(
        format_json_preserve_order(input),
        "{\n  \"b\": 1,\n  \"a\": 2\n}"
    );
    assert_eq!(json_to_yaml(input), "a: 2\nb: 1\n");
    assert_eq!(json_to_yaml_preserve_order(input), "b: 1\na: 2\n");
    // BOM だけが違う整形済みの JSON は BOM を除いた文字列にする
    assert_eq!(format_json("\u{FEFF}{}"), "{}");
    // 先頭以外の BOM は JSON として不正なので変換しない
    let inner = "{\"a\":\u{FEFF}1}";
    assert_eq!(format_json(inner), inner);
}

/// 同じオブジェクト内のキーが重複した JSON は変換せず元の文字列を返すこと
#[test]
fn test_json_functions_reject_duplicate_keys() {
    for input in [
        r#"{"a":1,"a":2}"#,
        r#"{"x":{"b":1,"b":2}}"#,
        r#"[{"a":1,"a":1}]"#,
        r#"{"a":1,"a":2}"#,
    ] {
        assert_eq!(format_json(input), input);
        assert_eq!(format_json_preserve_order(input), input);
        assert_eq!(json_to_yaml(input), input);
        assert_eq!(json_to_yaml_preserve_order(input), input);
    }
}

/// パースに失敗した入力は、失敗の理由を返すこと
#[test]
fn rejects_with_failure_reason() {
    for (input, expected) in [
        (r#"{"a":1,"b":}"#, ParseFailure::InvalidJson),
        (r#"{"a":1,}"#, ParseFailure::InvalidJson),
        ("", ParseFailure::InvalidJson),
        (r#"{"a":1,"a":2}"#, ParseFailure::DuplicateKey),
        (r#"[{"x":{"b":1,"b":2}}]"#, ParseFailure::DuplicateKey),
    ] {
        assert_eq!(super::format_json(input), Err(expected), "{input:?}");
        assert_eq!(
            super::format_json_preserve_order(input),
            Err(expected),
            "{input:?}"
        );
        assert_eq!(super::json_to_yaml(input), Err(expected), "{input:?}");
        assert_eq!(
            super::json_to_yaml_preserve_order(input),
            Err(expected),
            "{input:?}"
        );
    }
    // YAML で表現できない数値は、パースではなく変換の失敗として扱う
    let out_of_range = r#"{"a":1e400}"#;
    assert_eq!(
        super::json_to_yaml(out_of_range),
        Err(ParseFailure::UnrepresentableValue)
    );
    assert_eq!(
        super::json_to_yaml_preserve_order(out_of_range),
        Err(ParseFailure::UnrepresentableValue)
    );
    // 整形済み・対象外の入力は失敗ではない
    assert!(super::format_json("{}").is_ok());
    assert!(super::json_to_yaml("123").is_ok());
}

/// 別々のオブジェクトに同じキーがあっても重複として扱わないこと
#[test]
fn test_json_functions_accept_same_key_in_different_objects() {
    let input = r#"{"a":{"a":1},"b":[{"a":2},{"a":3}],"c":1.5e3}"#;
    assert!(matches!(format_json(input), Cow::Owned(_)));
    assert!(matches!(format_json_preserve_order(input), Cow::Owned(_)));
}

/// `json_to_yaml`: JSONをYAMLに変換できるようにすること
#[test]
fn test_json_to_yaml_valid() {
    let input = r#"{"name":"Alice","age":30}"#;
    let output = json_to_yaml(input);
    assert!(output.contains("name: Alice"));
    assert!(output.contains("age: 30"));
}

/// `json_to_yaml`: 不正 JSON は元の文字列を返すようにすること
#[test]
fn test_json_to_yaml_invalid() {
    let input = r#"{"a":}"#;
    assert_eq!(json_to_yaml(input), input);
}

/// `json_to_yaml_preserve_order`: キー順序が維持されるようにすること
#[test]
fn test_json_to_yaml_preserve_order() {
    let input = r#"{"z":1,"a":2,"m":3}"#;
    let output = json_to_yaml_preserve_order(input);
    let z_pos = output.find("z:").unwrap();
    let a_pos = output.find("a:").unwrap();
    let m_pos = output.find("m:").unwrap();
    assert!(z_pos < a_pos && a_pos < m_pos, "キー順序が保持されていない");
}

/// `json_to_yaml`: キーが辞書順になるようにすること
#[test]
fn test_json_to_yaml_sorts_keys() {
    let input = r#"{"z":1,"a":2}"#;
    let output = json_to_yaml(input);
    let a_pos = output.find("a:").unwrap();
    let z_pos = output.find("z:").unwrap();
    assert!(a_pos < z_pos, "キーが辞書順に並んでいない");
}

/// 配列を含む JSON の変換できるようにすること
#[test]
fn test_json_to_yaml_array() {
    let input = r"[1,2,3]";
    let output = json_to_yaml(input);
    assert!(output.contains("- 1"));
    assert!(output.contains("- 2"));
    assert!(output.contains("- 3"));
}

/// 既に Pretty な JSON は借用のまま返すようにすること
#[test]
fn test_format_json_already_pretty_returns_borrowed() {
    let input = "{\n  \"a\": 1\n}";
    let output = format_json(input);
    assert!(matches!(output, Cow::Borrowed(_)));
    assert_eq!(output.as_ref(), input);
}

/// パーサ上限超過の入力は整形をスキップすること
#[test]
fn test_format_json_skips_oversized_input() {
    use crate::consts::MAX_PARSER_INPUT_BYTES;

    let input = "a".repeat(MAX_PARSER_INPUT_BYTES + 1);
    let output = format_json(&input);
    assert!(matches!(output, Cow::Borrowed(_)));
    assert_eq!(output.len(), input.len());
}

/// パーサ上限超過の入力は YAML 変換をスキップすること
#[test]
fn test_json_to_yaml_skips_oversized_input() {
    use crate::consts::MAX_PARSER_INPUT_BYTES;

    let input = "a".repeat(MAX_PARSER_INPUT_BYTES + 1);
    let output = json_to_yaml(&input);
    assert!(matches!(output, Cow::Borrowed(_)));
    assert_eq!(output.len(), input.len());
}

/// 倍精度を超える整数を丸めずに整形すること
#[test]
fn test_format_json_keeps_large_integer() {
    let input = r#"{"z":12345678901234567890123,"a":-98765432109876543210}"#;
    // キー順序ソート・保持のどちらでも元の桁を保つ
    for output in [format_json(input), format_json_preserve_order(input)] {
        assert!(output.contains("12345678901234567890123"), "{output}");
        assert!(output.contains("-98765432109876543210"), "{output}");
    }
}

/// 小数の表記を元の JSON のまま整形すること
#[test]
fn test_format_json_keeps_decimal_text() {
    let input = r"[1.10,0.1000000000000000055511151231257827,1e400]";
    let output = format_json(input);
    assert!(output.contains("1.10"), "{output}");
    assert!(
        output.contains("0.1000000000000000055511151231257827"),
        "{output}"
    );
    assert!(output.contains("1e400"), "{output}");
}

/// 指数表記を元の書き方のまま整形すること
///
/// 文字列の中身と、`9` が並ぶ数値は書き換えないこと
#[test]
fn test_format_json_keeps_exponent_text() {
    let input = r#"{"b":[1E2,1e5,1E-3,1.5E+3,-2e07],"a":"1E2 \" 2E3","c":99999e5}"#;
    for output in [format_json(input), format_json_preserve_order(input)] {
        for expected in ["1E2", "1e5", "1E-3", "1.5E+3", "-2e07", "99999e5"] {
            assert!(output.contains(expected), "{expected}: {output}");
        }
        assert!(output.contains(r#""1E2 \" 2E3""#), "{output}");
        assert!(!output.contains("e+"), "{output}");
    }
}

/// 長い数字列と多数の指数表記が同居しても、置き換え後の JSON が入力の長さに比例する大きさに収まること
#[test]
fn test_exponent_mask_size_is_linear_in_input() {
    let long = "9".repeat(16 * 1024);
    // 仮数部が長い `e+` の数値は、置き換え対象外のまま入力に残る
    let input = format!("[{long},{long}e+0,{}1e5]", "1e5,".repeat(4 * 1024));
    let mask = ExponentMask::new(&input).expect("置き換える数値がある");
    assert!(mask.masked.len() < input.len() * 4, "{}", mask.masked.len());
}

/// 置き換え後の数値と同じ形の数値が入力にあっても、書き換えないこと
#[test]
fn test_format_json_keeps_numbers_resembling_mask() {
    let input = "[1e+0,2e+0,1e+00,1E5]";
    let expected = "[\n  1e+0,\n  2e+0,\n  1e+00,\n  1E5\n]";
    assert_eq!(format_json(input), expected);
    assert_eq!(format_json_preserve_order(input), expected);
}

/// 指数表記が不正な数値は、置き換えで正しい数値として扱わず失敗させること
#[test]
fn test_format_json_rejects_invalid_exponent_numbers() {
    for input in [
        "[1E]",
        "[01E5]",
        "[1.e5]",
        "[-E5]",
        "[--1E5]",
        "[1e5e5]",
        "[1E2,01E5]",
    ] {
        for result in [
            super::format_json(input),
            super::format_json_preserve_order(input),
        ] {
            assert!(
                matches!(result, Err(ParseFailure::InvalidJson)),
                "{input}: {result:?}"
            );
        }
    }
}

/// 指数表記を含む整形済みの JSON は元の文字列をそのまま返すこと
#[test]
fn test_format_json_exponent_already_formatted() {
    let input = "[
  1E2
]";
    assert!(matches!(format_json(input), Cow::Borrowed(_)));
}

/// YAML 変換で倍精度を超える整数を丸めずに数値として出力すること
#[test]
fn test_json_to_yaml_keeps_large_integer() {
    let input = r#"{"a":12345678901234567890123,"b":-98765432109876543210,"c":1.5}"#;
    // キー順序ソート・保持のどちらでも内部表現を出さず数値として出力する
    for output in [json_to_yaml(input), json_to_yaml_preserve_order(input)] {
        assert!(
            output.contains(
                "a: 12345678901234567890123
"
            ),
            "{output}"
        );
        assert!(
            output.contains(
                "b: -98765432109876543210
"
            ),
            "{output}"
        );
        assert!(
            output.contains(
                "c: 1.5
"
            ),
            "{output}"
        );
        assert!(!output.contains("serde_json"), "{output}");
    }
}

/// YAML 変換で 128 bit 整数を超える整数と 17 桁を超える小数を元の桁のまま出力すること
#[test]
fn test_json_to_yaml_keeps_digits_beyond_f64() {
    let input = concat!(
        r#"{"a":123456789012345678901234567890123456789012,"#,
        r#""b":3.141592653589793238462643,"#,
        r#""c":-0.1234567890123456789,"#,
        r#""d":1.00000000000000000001e5,"#,
        r#""e":12345678901234567890123456789012345678901e3,"#,
        r#""f":[1.5,0.1,9007199254740993]}"#
    );
    let expected = "\
a: 123456789012345678901234567890123456789012
b: 3.141592653589793238462643
c: -0.1234567890123456789
d: 1.00000000000000000001e+5
e: 12345678901234567890123456789012345678901.0e+3
f:
- 1.5
- 0.1
- 9007199254740993
";
    assert_eq!(json_to_yaml(input), expected);
    assert_eq!(json_to_yaml_preserve_order(input), expected);
}

/// オブジェクトでも配列でもない JSON は YAML へ変換せず元の文字列を返すこと
#[test]
fn test_json_to_yaml_keeps_scalar_only_input() {
    for input in [
        "\"plain text\"",
        "123",
        "1.5",
        "true",
        "null",
        " 123 ",
        "\u{FEFF}\"text\"",
    ] {
        assert!(matches!(json_to_yaml(input), Cow::Borrowed(_)), "{input:?}");
        assert!(
            matches!(json_to_yaml_preserve_order(input), Cow::Borrowed(_)),
            "{input:?}"
        );
    }
    // 空のオブジェクト・配列は変換する
    assert_eq!(json_to_yaml("{}"), "{}\n");
    assert_eq!(json_to_yaml_preserve_order("[]"), "[]\n");
}

/// 桁を保った数値を YAML から JSON へ戻すと元の JSON と同じ数値になること
#[test]
fn test_json_yaml_round_trip_keeps_digits_beyond_f64() {
    use crate::refiner::transform::yaml::yaml_to_json;

    let input =
        r#"{"a":123456789012345678901234567890123456789012,"b":3.141592653589793238462643}"#;
    let yaml = json_to_yaml(input);
    let json = yaml_to_json(&yaml).expect("YAML として読める");
    assert!(
        json.contains("\"a\": 123456789012345678901234567890123456789012"),
        "{json}"
    );
    assert!(json.contains("\"b\": 3.141592653589793238462643"), "{json}");
}

/// 整数の `-0` と `-0.0` の符号を保つこと
#[test]
fn test_json_to_yaml_keeps_negative_zero() {
    for output in [
        json_to_yaml(r#"{"a":-0,"b":-0.0,"c":0}"#),
        json_to_yaml_preserve_order(r#"{"a":-0,"b":-0.0,"c":0}"#),
    ] {
        assert_eq!(output, "a: -0\nb: -0.0\nc: 0\n");
    }
}

/// 数値と同じ形の文字列は桁を保った数値と取り違えず文字列のまま出力すること
#[test]
fn test_json_to_yaml_keeps_number_like_strings() {
    let input = r#"{"a":"3.141592653589793238462643","b":3.141592653589793238462643}"#;
    let output = json_to_yaml(input);
    assert_eq!(
        output,
        "a: '3.141592653589793238462643'\nb: 3.141592653589793238462643\n"
    );
}

/// YAML 1.1 で真偽値になる文字列は引用符で囲って出力すること
#[test]
fn test_json_to_yaml_quotes_yaml11_bool_words() {
    let input = r#"{"a":"yes","b":"No","c":"ON","d":"off","e":"y","f":"N"}"#;
    for output in [json_to_yaml(input), json_to_yaml_preserve_order(input)] {
        for expected in [
            "a: 'yes'
",
            "b: 'No'
",
            "c: 'ON'
",
            "d: 'off'
",
            "e: 'y'
",
            "f: 'N'
",
        ] {
            assert!(output.contains(expected), "{output}");
        }
    }
}

/// キーと配列要素の真偽値語も引用符で囲うようにすること
#[test]
fn test_json_to_yaml_quotes_yaml11_bool_words_in_keys_and_arrays() {
    let input = r#"{"on":["yes","no"],"k":{"y":"n"}}"#;
    for output in [json_to_yaml(input), json_to_yaml_preserve_order(input)] {
        assert!(output.contains("'on':"), "{output}");
        assert!(output.contains("- 'yes'"), "{output}");
        assert!(output.contains("- 'no'"), "{output}");
        assert!(output.contains("'y': 'n'"), "{output}");
    }
}

/// YAML 1.1 で日付・timestamp・整数・60 進数になる文字列は引用符で囲って出力すること
#[test]
fn test_json_to_yaml_quotes_yaml11_non_string_forms() {
    let input = r#"{"h":"2024-01-01","t":"2024-01-01T00:00:00Z","l":"1_000","i":"1:30","s":"2024-01-01 00:00:00 +09:00","x":"0x_FF","f":"190:20:30.15"}"#;
    for output in [json_to_yaml(input), json_to_yaml_preserve_order(input)] {
        for expected in [
            "h: '2024-01-01'\n",
            "t: '2024-01-01T00:00:00Z'\n",
            "l: '1_000'\n",
            "i: '1:30'\n",
            "s: '2024-01-01 00:00:00 +09:00'\n",
            "x: '0x_FF'\n",
            "f: '190:20:30.15'\n",
        ] {
            assert!(output.contains(expected), "{output}");
        }
    }
}

/// 日付・時刻に似るだけの文字列は引用符を付けないようにすること
#[test]
fn test_json_to_yaml_keeps_date_like_strings_plain() {
    let input = r#"{"a":"2024-01-01 meeting","b":"12:00pm","c":"v1_000","d":"1:60","e":"2024-01"}"#;
    let output = json_to_yaml(input);
    assert_eq!(
        output,
        "a: 2024-01-01 meeting
b: 12:00pm
c: v1_000
d: 1:60
e: 2024-01
"
    );
}

/// 真偽値語を含むだけの文字列や、他の語は引用符を付けないようにすること
#[test]
fn test_json_to_yaml_keeps_other_strings_plain() {
    let input = r#"{"a":"yes sir","b":"yesterday","c":"ok"}"#;
    let output = json_to_yaml(input);
    assert_eq!(
        output,
        "a: yes sir
b: yesterday
c: ok
"
    );
}

/// 置き換え用の接頭辞を含む入力でも文字列を壊さないようにすること
#[test]
fn test_json_to_yaml_survives_prefix_collision() {
    let input = r#"{"a":"__clip_refiner_yaml11_yes__","b":"yes"}"#;
    let output = json_to_yaml(input);
    assert_eq!(
        output,
        "a: __clip_refiner_yaml11_yes__
b: 'yes'
"
    );
}

/// YAML で表現できない数値は元の文字列を返すようにすること
#[test]
fn test_json_to_yaml_out_of_range_number_returns_input() {
    let input = r#"{"a":1e400}"#;
    assert_eq!(json_to_yaml(input), input);
    assert_eq!(json_to_yaml_preserve_order(input), input);
}
