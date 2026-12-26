/**
 * 検索の照合用にテキストを正規化する
 *
 * NFKC で全角英数字・半角カナなどの表記ゆれを揃えてから小文字化する
 * ギリシャ文字の語末形 `ς` は、文字列を区切って小文字化した結果と揃うように `σ` にする
 */
export function normalizeText(text: string): string {
    return text.normalize('NFKC').toLowerCase().replaceAll('ς', 'σ');
}
