use super::*;

// 失敗時は元の文字列を返す形で検証できるよう、変換関数を包む
// 失敗の理由は `rejects_with_failure_reason` で検証する
fn yaml_to_json(text: &str) -> Cow<'_, str> {
    super::yaml_to_json(text).unwrap_or(Cow::Borrowed(text))
}

fn yaml_to_json_preserve_order(text: &str) -> Cow<'_, str> {
    super::yaml_to_json_preserve_order(text).unwrap_or(Cow::Borrowed(text))
}

/// パースに失敗した入力は、失敗の理由を返すこと
#[test]
fn rejects_with_failure_reason() {
    for (input, expected) in [
        ("a: 1\n  b: 2", ParseFailure::InvalidYaml),
        ("a: [1, 2\n", ParseFailure::InvalidYaml),
        ("a: 1\na: 2\n", ParseFailure::DuplicateKey),
        ("- {a: 1, a: 2}\n", ParseFailure::DuplicateKey),
        ("<<: {a: 1}\n<<: {b: 2}\n", ParseFailure::DuplicateKey),
        ("a: .inf\n", ParseFailure::NonFiniteNumber),
        ("- 1\n- [.NaN]\n", ParseFailure::NonFiniteNumber),
        ("a: !Tag -.INF\n", ParseFailure::NonFiniteNumber),
        ("i: 1e400\n", ParseFailure::NonFiniteNumber),
        ("- -1.5E999\n", ParseFailure::NonFiniteNumber),
        ("a: !Tag 1e400\n", ParseFailure::NonFiniteNumber),
        ("a: {b: [+1e400]}\n", ParseFailure::NonFiniteNumber),
    ] {
        assert_eq!(super::yaml_to_json(input), Err(expected), "{input:?}");
        assert_eq!(
            super::yaml_to_json_preserve_order(input),
            Err(expected),
            "{input:?}"
        );
    }
    // 変換の対象外 (マッピングも配列も含まない) は失敗ではない
    assert!(super::yaml_to_json("plain text").is_ok());
}

/// 引用符付き・`!!str` タグ付き・ブロックスカラーの `1e400` は文字列のまま変換すること
#[test]
fn keeps_overflowing_float_like_strings() {
    let input = "a: '1e400'\nb: \"1e400\"\nc: !!str 1e400\nd: |\n  1e400\ne: inf\n";
    let output = yaml_to_json(input);
    assert!(output.contains("\"a\": \"1e400\""), "{output}");
    assert!(output.contains("\"b\": \"1e400\""), "{output}");
    assert!(output.contains("\"c\": \"1e400\""), "{output}");
    assert!(output.contains("\"d\": \"1e400\\n\""), "{output}");
    assert!(output.contains("\"e\": \"inf\""), "{output}");
}

/// 有効な YAML を JSON に変換できるようにすること
#[test]
fn test_yaml_to_json_valid() {
    let input = "b: 1\na: 2\n";
    let output = yaml_to_json(input);
    assert!(output.contains("\"a\": 2"));
}

/// 不正な YAML は元の文字列を返すようにすること
#[test]
fn test_yaml_to_json_invalid() {
    let input = "a: 1\n  b: 2";
    assert_eq!(yaml_to_json(input), input);
}

/// 有効な YAML をキー順序を維持した JSON に変換できるようにすること
#[test]
fn test_yaml_to_json_preserve_order_valid() {
    let input = "b: 1\na: 2\n";
    let output = yaml_to_json_preserve_order(input);
    let b_pos = output.find("\"b\"").expect("b キーが含まれる");
    let a_pos = output.find("\"a\"").expect("a キーが含まれる");
    assert!(b_pos < a_pos, "YAML のキー順序が維持されていない");
}

/// 不正な YAML (キー順序保持版) は元の文字列を返すようにすること
#[test]
fn test_yaml_to_json_preserve_order_invalid() {
    let input = "a: 1\n  b: 2";
    assert_eq!(yaml_to_json_preserve_order(input), input);
}

/// `u64` / `i64` を超える整数を桁を保って JSON に変換すること
#[test]
fn test_yaml_to_json_keeps_large_integers() {
    let input = "- 18446744073709551616\n- -170141183460469231731687303715884105728\n";
    let expected = "[\n  18446744073709551616,\n  -170141183460469231731687303715884105728\n]";
    assert_eq!(yaml_to_json(input), expected);
    assert_eq!(yaml_to_json_preserve_order(input), expected);
}

/// 倍精度を超える整数・小数を元の桁のまま JSON に変換すること
#[test]
fn test_yaml_to_json_keeps_digits_beyond_f64() {
    let input = "a: 123456789012345678901234567890123456789012\n\
                 b: 3.141592653589793238462643\n\
                 c: [1.5, -0.1234567890123456789, 9007199254740993]\n\
                 d: {e: 1.0000000000000000001e5, f: '3.141592653589793238462643'}\n";
    let expected = "{\n  \"a\": 123456789012345678901234567890123456789012,\n  \
                    \"b\": 3.141592653589793238462643,\n  \
                    \"c\": [\n    1.5,\n    -0.1234567890123456789,\n    9007199254740993\n  ],\n  \
                    \"d\": {\n    \"e\": 1.0000000000000000001e+5,\n    \
                    \"f\": \"3.141592653589793238462643\"\n  }\n}";
    assert_eq!(yaml_to_json(input), expected);
    assert_eq!(yaml_to_json_preserve_order(input), expected);
}

/// 桁が変わらない長い数値は従来どおりの表記で変換すること
#[test]
fn test_yaml_to_json_keeps_long_exact_numbers_as_before() {
    let input = "a: 1.50000000000000000000\nb: 0x1F\nc: 1234567890123456\n";
    let expected = "{\n  \"a\": 1.5,\n  \"b\": 31,\n  \"c\": 1234567890123456\n}";
    assert_eq!(yaml_to_json(input), expected);
    assert_eq!(yaml_to_json_preserve_order(input), expected);
}

/// タグ付きの値でも桁を保って変換すること
#[test]
fn test_yaml_to_json_keeps_digits_in_tagged_values() {
    let input = "a: !Ref 3.141592653589793238462643\nb: !Tag [18446744073709551616]\n";
    let expected =
        "{\n  \"a\": 3.141592653589793238462643,\n  \"b\": [\n    18446744073709551616\n  ]\n}";
    assert_eq!(yaml_to_json(input), expected);
    assert_eq!(yaml_to_json_preserve_order(input), expected);
}

/// 重複キーを含む YAML は、桁の長い数値があっても元の文字列を返すこと
#[test]
fn test_yaml_to_json_rejects_duplicate_keys_with_long_numbers() {
    let input = "a: 1\na: 3.141592653589793238462643\n";
    assert_eq!(yaml_to_json(input), input);
    assert_eq!(yaml_to_json_preserve_order(input), input);
}

/// 数値や真偽値のキーを文字列のキーとして JSON に変換すること
#[test]
fn test_yaml_to_json_preserve_order_accepts_non_string_keys() {
    let output = yaml_to_json_preserve_order("2: b\ntrue: c\n1: a\n");
    assert_eq!(
        output,
        "{\n  \"2\": \"b\",\n  \"true\": \"c\",\n  \"1\": \"a\"\n}"
    );
}

/// タグを捨てて、付けられた値だけを JSON に変換すること
#[test]
fn test_yaml_to_json_drops_tags() {
    for input in ["a: !Ref b\n", "a: !custom b\n"] {
        let expected = "{\n  \"a\": \"b\"\n}";
        assert_eq!(yaml_to_json(input), expected);
        assert_eq!(yaml_to_json_preserve_order(input), expected);
    }
    assert_eq!(yaml_to_json("- !custom 1\n"), "[\n  1\n]");
    assert_eq!(
        yaml_to_json("a: !Seq [1, !Inner 2]\nb: !Map {c: !Str d}\n"),
        "{\n  \"a\": [\n    1,\n    2\n  ],\n  \"b\": {\n    \"c\": \"d\"\n  }\n}"
    );
}

/// `---` で区切った複数のドキュメントを配列にして変換すること
#[test]
fn test_yaml_to_json_collects_multiple_documents() {
    let input = "a: 1\n---\n- x\n---\n3\n";
    let expected = "[\n  {\n    \"a\": 1\n  },\n  [\n    \"x\"\n  ],\n  3\n]";
    assert_eq!(yaml_to_json(input), expected);
    assert_eq!(yaml_to_json_preserve_order(input), expected);
    // 桁を保つ数値も、ドキュメントをまたいで元の表記になる
    assert_eq!(
        yaml_to_json("- 1.5\n---\n3.141592653589793238462643\n"),
        "[\n  [\n    1.5\n  ],\n  3.141592653589793238462643\n]"
    );
}

/// ドキュメントが 1 つだけなら、先頭の `---` や末尾の `...` があっても配列にしないこと
#[test]
fn test_yaml_to_json_single_document_is_not_wrapped() {
    assert_eq!(yaml_to_json("---\na: 1\n"), "{\n  \"a\": 1\n}");
    assert_eq!(yaml_to_json("---\na: 1\n...\n"), "{\n  \"a\": 1\n}");
}

/// マッピングも配列も含まない入力は、引用符を付けたりせず元の文字列を返すこと
#[test]
fn test_yaml_to_json_keeps_scalar_only_input() {
    for input in [
        // ただの文章・数値・真偽値・null
        "plain text here",
        "これはただの文章です。\n2 行目です。\n",
        "\"quoted\"",
        "123",
        "true",
        "null",
        "~",
        "!custom 1\n",
        "---\nplain text\n",
        // ドキュメントが無い入力
        "",
        "# comment\n",
        // `---` で区切っただけの文章
        "first\n---\nsecond\n",
        "1.5\n---\n3.141592653589793238462643\n",
    ] {
        assert!(matches!(yaml_to_json(input), Cow::Borrowed(_)), "{input:?}");
        assert!(
            matches!(yaml_to_json_preserve_order(input), Cow::Borrowed(_)),
            "{input:?}"
        );
    }
}

/// 空のマッピング・配列や、マッピング・配列を 1 つでも含む複数ドキュメントは変換すること
#[test]
fn test_yaml_to_json_converts_collections_with_scalars() {
    assert_eq!(yaml_to_json("{}"), "{}");
    assert_eq!(yaml_to_json("[]"), "[]");
    assert_eq!(
        yaml_to_json("text\n---\na: 1\n"),
        "[\n  \"text\",\n  {\n    \"a\": 1\n  }\n]"
    );
}

/// 同じマッピング内の重複キーは変換せず元の文字列を返すこと
#[test]
fn test_yaml_to_json_rejects_duplicate_keys() {
    for input in [
        "a: 1\na: 2\n",
        "x:\n  b: 1\n  b: 2\n",
        "- {a: 1, a: 2}\n",
        "1: x\n'1': y\n",
        "<<: {a: 1}\n<<: {b: 2}\n",
    ] {
        assert_eq!(yaml_to_json(input), input);
        assert_eq!(yaml_to_json_preserve_order(input), input);
    }
    // 別々のマッピングに同じキーがあっても重複ではない
    assert!(matches!(yaml_to_json("- a: 1\n- a: 2\n"), Cow::Owned(_)));
}

/// マージキーを展開し、明示したキーを優先して足りないキーを末尾に加えること
#[test]
fn test_yaml_to_json_expands_merge_keys() {
    let input = "base: &base\n  a: 1\n  b: 2\nchild:\n  <<: *base\n  b: 3\n  c: 4\n";
    let expected = "{\n  \"base\": {\n    \"a\": 1,\n    \"b\": 2\n  },\n  \
                    \"child\": {\n    \"b\": 3,\n    \"c\": 4,\n    \"a\": 1\n  }\n}";
    assert_eq!(yaml_to_json(input), expected);
    assert_eq!(yaml_to_json_preserve_order(input), expected);
}

/// マージキーに配列を渡すと、先頭に近いマッピングを優先して取り込むこと
#[test]
fn test_yaml_to_json_expands_merge_key_sequence() {
    let input = "x: &x {a: 1, b: 1}\ny: &y {b: 2, c: 2}\nz:\n  <<: [*x, *y]\n  d: 4\n";
    let output = yaml_to_json(input);
    let value: serde_json::Value = serde_json::from_str(&output).expect("JSON として読める");
    assert_eq!(
        value["z"],
        serde_json::json!({"a": 1, "b": 1, "c": 2, "d": 4})
    );
    assert!(!output.contains("<<"), "{output}");
}

/// マッピングを取り込めない `<<` は通常のキーとして残すこと
#[test]
fn test_yaml_to_json_keeps_non_mapping_merge_key() {
    assert_eq!(yaml_to_json("<<: 1\n"), "{\n  \"<<\": 1\n}");
    assert_eq!(
        yaml_to_json("<<: [1, 2]\n"),
        "{\n  \"<<\": [\n    1,\n    2\n  ]\n}"
    );
}

/// 先頭の BOM を無視して変換すること
#[test]
fn test_yaml_to_json_ignores_leading_bom() {
    assert_eq!(yaml_to_json("\u{FEFF}a: 1\n"), "{\n  \"a\": 1\n}");
    assert_eq!(
        yaml_to_json_preserve_order("\u{FEFF}a: 1\n"),
        "{\n  \"a\": 1\n}"
    );
}

/// `.inf` / `.nan` を含む YAML は null へ変えず元の文字列を返すようにすること
#[test]
fn test_yaml_to_json_rejects_non_finite_numbers() {
    for input in [
        "a: .inf
",
        "a: -.INF
",
        "a: .nan
",
        "- 1
- [.NaN]
",
        "a: !Tag .inf
",
        "a: {b: .Inf}
",
    ] {
        assert_eq!(yaml_to_json(input), input);
        assert_eq!(yaml_to_json_preserve_order(input), input);
    }
}

/// 有限の小数と、`.inf` に似た文字列は従来どおり変換すること
#[test]
fn test_yaml_to_json_keeps_finite_numbers_and_inf_like_strings() {
    let input = "a: 1.5
b: \".inf\"
c: .infinity
";
    let expected = "{
  \"a\": 1.5,
  \"b\": \".inf\",
  \"c\": \".infinity\"
}";
    assert_eq!(yaml_to_json(input), expected);
    assert_eq!(yaml_to_json_preserve_order(input), expected);
}

/// 整数の `-0` と `-0.0` の符号を保つこと
#[test]
fn test_yaml_to_json_keeps_negative_zero() {
    let input = "a: -0\nb: -0.0\nc: [-0, 0]\n";
    for output in [yaml_to_json(input), yaml_to_json_preserve_order(input)] {
        assert!(output.contains("\"a\": -0,"), "{output}");
        assert!(output.contains("\"b\": -0.0,"), "{output}");
        assert!(output.contains("-0,\n    0\n"), "{output}");
    }
}

/// 入れ子が上限を超える YAML だけを、理由付きで変換しないこと
#[test]
fn test_yaml_to_json_nesting_limit() {
    let flow_map = |depth: usize| format!("{}1{}", "{a: ".repeat(depth), "}".repeat(depth));
    let flow_seq = |depth: usize| format!("{}1{}", "[".repeat(depth), "]".repeat(depth));
    let block_seq = |depth: usize| format!("{}1", "- ".repeat(depth));
    for make in [&flow_map as &dyn Fn(usize) -> String, &flow_seq, &block_seq] {
        // 上限ちょうどは変換する
        let input = make(MAX_YAML_NESTING_DEPTH);
        assert!(super::yaml_to_json(&input).is_ok(), "{input}");
        let input = make(MAX_YAML_NESTING_DEPTH + 1);
        assert_eq!(
            super::yaml_to_json(&input),
            Err(ParseFailure::YamlNestingTooDeep),
            "{input}"
        );
    }
    // 2 つ目以降のドキュメントも検査する
    let input = format!("a: 1\n---\n{}", flow_seq(MAX_YAML_NESTING_DEPTH + 1));
    assert_eq!(
        super::yaml_to_json(&input),
        Err(ParseFailure::YamlNestingTooDeep)
    );
    // 通知の上限値を定数とそろえる
    assert!(
        ParseFailure::YamlNestingTooDeep
            .user_message()
            .contains(&format!("({MAX_YAML_NESTING_DEPTH} 階層)"))
    );
}

/// 文字列の中の括弧や、並んでいるだけの括弧は入れ子に数えないこと
#[test]
fn test_yaml_to_json_nesting_ignores_non_nested_brackets() {
    let run = "[{".repeat(MAX_YAML_NESTING_DEPTH);
    let siblings = "- [{}]\n".repeat(MAX_YAML_NESTING_DEPTH * 2);
    for input in [
        format!("a: '{run}'\n"),
        format!("a: \"{run}\"\n"),
        format!("a: x{run}\n"),
        format!("a: 1 # {run}\n"),
        format!("a: |\n  {run}\n  {run}\nb: 1\n"),
        siblings,
    ] {
        assert!(super::yaml_to_json(&input).is_ok(), "{input}");
    }
}

/// 極端に深い入れ子の YAML でも短時間で終わること
#[test]
fn test_yaml_to_json_deep_nesting_is_fast() {
    let start = std::time::Instant::now();
    for unit in ["{\"a\":", "{a: ", "[", "- ", "? "] {
        let input = unit.repeat(crate::consts::MAX_PARSER_INPUT_BYTES / unit.len());
        assert_eq!(
            super::yaml_to_json(&input),
            Err(ParseFailure::YamlNestingTooDeep),
            "{unit}"
        );
    }
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
}

/// パーサ上限超過の入力は JSON 変換をスキップすること
#[test]
fn test_yaml_to_json_skips_oversized_input() {
    use crate::consts::MAX_PARSER_INPUT_BYTES;

    let input = "a".repeat(MAX_PARSER_INPUT_BYTES + 1);
    let output = yaml_to_json(&input);
    assert!(matches!(output, Cow::Borrowed(_)));
    assert_eq!(output.len(), input.len());
}

/// パーサ上限超過の入力はキー順序保持でもスキップすること
#[test]
fn test_yaml_to_json_preserve_order_skips_oversized_input() {
    use crate::consts::MAX_PARSER_INPUT_BYTES;

    let input = "a".repeat(MAX_PARSER_INPUT_BYTES + 1);
    let output = yaml_to_json_preserve_order(&input);
    assert!(matches!(output, Cow::Borrowed(_)));
    assert_eq!(output.len(), input.len());
}
