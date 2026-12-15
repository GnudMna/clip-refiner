// ======================================================================
// 表示完了の通知
// ======================================================================

/** 表示後の描画完了を伝える IPC メッセージ (Rust の `SHOWN_IPC_MESSAGE` と一致させる) */
const SHOWN_IPC_MESSAGE = '__shown';

/**
 * 表示時のデータ反映が画面に描画された時点で Rust へ通知する
 *
 * 2 回目の `requestAnimationFrame` は、1 回目の時点のフレームを描画した後に呼ばれる。
 * Rust はこの通知までの時間を表示時間として記録し、E2E の準備完了とする
 */
export function notifyShownAfterPaint(): void {
    requestAnimationFrame(() => {
        requestAnimationFrame(() => {
            window.ipc.postMessage(SHOWN_IPC_MESSAGE);
        });
    });
}
