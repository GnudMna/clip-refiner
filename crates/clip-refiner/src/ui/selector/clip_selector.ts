/**
 * 登録クリップセレクター UI (DOM / IPC)
 */
import { requiredById, requiredChild } from '../shared/dom.ts';
import { notifyShownAfterPaint } from '../shared/shown_ipc.ts';

import SelectorCommon from './selector_common.ts';
import { closeSelectorWindow, postIpc } from './selector_ipc.ts';
import ClipSelectorLogic from './clip_selector_logic.ts';

import type { ClipSelectorFocusInput } from '../ipc.ts';
import type { ClipSelectorItem } from './clip_selector_logic.ts';

const {
    normalizeQuery,
    highlightText,
    createSelection,
    handleArrowKeys,
    handleHomeEndKeys,
    handleEscapeKey,
    focusSearchInput,
} = SelectorCommon;

const {
    imagePreviewSource,
    itemMatches,
    isRegisterIndex,
    totalRows,
    selectedItemId,
    nextSelectionAfterFilter,
    emptyListMessage,
    resolveActivateSelection,
    selectMessage,
    registerMessage,
    deleteMessage,
    moveMessage,
    templateMessage,
    fullTextMessage,
    canRequestFullText,
    fullTextToShow,
    imagePreviewMessage,
    needsImagePreview,
    imagePreviewToShow,
    keepOnlyImagePreview,
    differsOnlyInImages,
    resolveTemplateToggle,
    counterResetMessage,
    resolveCounterReset,
    counterBadgeText,
    canReorder,
    moveTargetIndex,
    resolveDeleteRequest,
    resolveDeleteKey,
    buildRegisterRowInnerHtml,
} = ClipSelectorLogic;

const input = document.getElementById('input') as HTMLInputElement;
const results = requiredById('results');

let items: ClipSelectorItem[] = [];
let filtered: ClipSelectorItem[] = [];
const selection = createSelection(results, () => totalRows(filtered.length));
/**
 * 削除の確認待ちのクリップ ID (なければ `null`)
 */
let pendingDeleteId: string | null = null;

const imageHoverPreview = requiredById('image-hover-preview');
const imageHoverPreviewImg = requiredChild(imageHoverPreview, 'img') as HTMLImageElement;
const imageHoverPreviewCaption = requiredChild(imageHoverPreview, '.image-hover-preview-caption');

/** ホバー中の画像クリップ (なければ `null`) */
let imageHoverItem: ClipSelectorItem | null = null;
/** ホバー中の画像クリップの表示要素 */
let imageHoverAnchor: HTMLElement | null = null;

/** 画像ホバープレビューを非表示にし、ホバー中の対象を外す */
function hideImageHoverPreview(): void {
    imageHoverItem = null;
    imageHoverAnchor = null;
    hideImageHoverPreviewElement();
}

/** 画像ホバープレビューの表示だけを消す */
function hideImageHoverPreviewElement(): void {
    imageHoverPreview.classList.remove('is-visible');
    imageHoverPreview.setAttribute('aria-hidden', 'true');
    imageHoverPreviewImg.removeAttribute('src');
    imageHoverPreviewCaption.textContent = '';
}

/** 画像ホバープレビューを画面中央付近に配置する */
function positionImageHoverPreview(): void {
    const margin = 10;

    imageHoverPreview.style.left = '0px';
    imageHoverPreview.style.top = '0px';
    imageHoverPreview.classList.add('is-visible');

    const previewRect = imageHoverPreview.getBoundingClientRect();
    let left = (window.innerWidth - previewRect.width) / 2;
    let top = (window.innerHeight - previewRect.height) / 2;

    left = Math.max(margin, Math.min(left, window.innerWidth - previewRect.width - margin));
    top = Math.max(margin, Math.min(top, window.innerHeight - previewRect.height - margin));

    imageHoverPreview.style.left = `${left}px`;
    imageHoverPreview.style.top = `${top}px`;
}

/**
 * ホバー中の画像クリップのプレビューを表示する
 *
 * 大きいプレビューが届くまでは一覧のサムネイルを拡大して見せる
 */
function renderImageHoverPreview(): void {
    const item = imageHoverItem;
    const src = item ? imagePreviewSource(item) : null;
    if (!item || !src || item.kind !== 'image' || !imageHoverAnchor) {
        hideImageHoverPreviewElement();
        return;
    }

    imageHoverPreviewImg.src = src;
    imageHoverPreviewCaption.textContent = item.preview || item.label;
    imageHoverPreview.setAttribute('aria-hidden', 'false');
    positionImageHoverPreview();
}

/**
 * 画像クリップのホバープレビューを表示し、未取得なら Rust へ要求する
 */
function showImageHoverPreview(item: ClipSelectorItem, anchorEl: HTMLElement): void {
    imageHoverItem = item;
    imageHoverAnchor = anchorEl;
    if (needsImagePreview(item)) {
        postIpc(imagePreviewMessage(item.id));
    }
    renderImageHoverPreview();
}

/**
 * Rust から受け取った画像プレビューを直近の 1 件だけ保持し、ホバー中ならその場で差し替える
 *
 * Rust WebView から `window.showClipImagePreview(id, url)` として呼び出す
 */
window.showClipImagePreview = (id: number | string, url: unknown) => {
    const src = imagePreviewToShow(url);
    if (src === null) {
        return;
    }
    keepOnlyImagePreview(items, String(id), src);
    if (imageHoverItem && imageHoverItem.id === String(id)) {
        imageHoverItem.hover_preview = src;
        renderImageHoverPreview();
    }
};

/**
 * サムネイル要素にホバープレビューをバインドする
 */
function bindImageHoverPreview(item: ClipSelectorItem, previewTarget: HTMLElement): void {
    previewTarget.onmouseenter = () => {
        showImageHoverPreview(item, previewTarget);
    };
    previewTarget.onmouseleave = () => {
        hideImageHoverPreview();
    };
}

results.addEventListener('mouseleave', hideImageHoverPreview);
results.addEventListener('scroll', hideImageHoverPreview, { passive: true });
input.addEventListener('mouseenter', hideImageHoverPreview);

// ======================================================================
// テキスト全文のホバー表示
// ======================================================================
/** 全文を要求するまでのカーソル静止時間 (ms) */
const TEXT_HOVER_DELAY_MS = 400;

const textHoverPreview = requiredById('text-hover-preview');

let textHoverTimer: ReturnType<typeof setTimeout> | null = null;
let textHoverItem: ClipSelectorItem | null = null;
let textHoverAnchor: HTMLElement | null = null;

/** テキスト全文のホバー表示を非表示にし、待機中の要求を取り消す */
function hideTextHoverPreview(): void {
    if (textHoverTimer !== null) {
        clearTimeout(textHoverTimer);
        textHoverTimer = null;
    }
    textHoverItem = null;
    textHoverAnchor = null;
    textHoverPreview.classList.remove('is-visible');
    textHoverPreview.setAttribute('aria-hidden', 'true');
    textHoverPreview.textContent = '';
}

/**
 * テキスト全文のホバー表示を対象行の上下どちらか広い側に配置する
 */
function positionTextHoverPreview(anchorEl: HTMLElement): void {
    const margin = 10;
    const gap = 4;
    const anchorRect = anchorEl.getBoundingClientRect();
    const previewRect = textHoverPreview.getBoundingClientRect();
    const spaceBelow = window.innerHeight - anchorRect.bottom - margin;
    const spaceAbove = anchorRect.top - margin;

    let top =
        previewRect.height + gap <= spaceBelow || spaceBelow >= spaceAbove
            ? anchorRect.bottom + gap
            : anchorRect.top - previewRect.height - gap;
    top = Math.max(margin, Math.min(top, window.innerHeight - previewRect.height - margin));

    textHoverPreview.style.top = `${top}px`;
}

/**
 * カーソルが止まったテキスト行の全文を Rust へ要求する予約をする
 */
function scheduleTextHoverPreview(item: ClipSelectorItem, rowEl: HTMLElement): void {
    if (textHoverItem === item) {
        return;
    }
    hideTextHoverPreview();
    if (!canRequestFullText(item)) {
        return;
    }
    textHoverItem = item;
    textHoverAnchor = rowEl;
    textHoverTimer = setTimeout(() => {
        textHoverTimer = null;
        postIpc(fullTextMessage(item.id));
    }, TEXT_HOVER_DELAY_MS);
}

/**
 * Rust から受け取った全文をホバー表示する
 *
 * Rust WebView から `window.showClipFullText(id, text)` として呼び出す
 * 応答待ちの間にカーソルが別の行へ移っていた場合は破棄する
 */
window.showClipFullText = (id: number | string, text: unknown) => {
    if (!textHoverItem || !textHoverAnchor || textHoverItem.id !== String(id)) {
        return;
    }
    const body = fullTextToShow(text);
    if (body === null) {
        return;
    }
    textHoverPreview.textContent = body;
    textHoverPreview.setAttribute('aria-hidden', 'false');
    textHoverPreview.classList.add('is-visible');
    positionTextHoverPreview(textHoverAnchor);
};

results.addEventListener('mouseleave', hideTextHoverPreview);
results.addEventListener('scroll', hideTextHoverPreview, { passive: true });
input.addEventListener('mouseenter', hideTextHoverPreview);

/**
 * クリップ 1 行分の DOM 要素を生成する
 */
function createItem(item: ClipSelectorItem, index: number, query: string): HTMLDivElement {
    const div = document.createElement('div');
    const isImage = item.kind === 'image';
    div.className =
        'item' + (isImage ? ' item--image' : '') + (index === selection.index ? ' selected' : '');

    const content = document.createElement('div');
    content.className = 'item-content';

    if (isImage) {
        let previewTarget: HTMLElement;
        if (item.thumbnail) {
            const img = document.createElement('img');
            img.className = 'item-thumbnail';
            img.src = item.thumbnail;
            img.alt = '';
            img.loading = 'lazy';
            previewTarget = img;
        } else {
            // サムネイルを作れなかった画像も、ホバー時に大きいプレビューを取りに行く
            const placeholder = document.createElement('div');
            placeholder.className = 'item-thumbnail item-thumbnail--placeholder';
            placeholder.textContent = '🖼';
            placeholder.setAttribute('aria-hidden', 'true');
            previewTarget = placeholder;
        }
        content.appendChild(previewTarget);
        bindImageHoverPreview(item, previewTarget);
    }

    const modeInfo = document.createElement('div');
    modeInfo.className = 'mode-info';
    const label = document.createElement('span');
    label.className = 'label';
    label.innerHTML = highlightText(item.label, query);
    modeInfo.appendChild(label);
    if (item.template) {
        const badge = document.createElement('span');
        badge.className = 'template-badge';
        badge.textContent = 'テンプレート';
        badge.title = 'コピー時に {date} などを展開する';
        modeInfo.appendChild(badge);
    }
    const counterText = counterBadgeText(item);
    if (counterText) {
        const counterBadge = document.createElement('span');
        counterBadge.className = 'template-badge';
        counterBadge.textContent = counterText;
        counterBadge.title = '{counter} で最後に使った連番。Ctrl+R で 1 から数え直す';
        modeInfo.appendChild(counterBadge);
    }
    content.appendChild(modeInfo);

    if (item.preview && !isImage) {
        const hint = document.createElement('span');
        hint.className = 'value-hint';
        hint.innerHTML = highlightText(item.preview, query);
        content.appendChild(hint);
    }

    div.appendChild(content);

    if (item.id === pendingDeleteId) {
        div.classList.add('item--confirming-delete');
        div.appendChild(createDeleteConfirmButtons(item.id));
    } else {
        if (canReorder(query)) {
            div.appendChild(createReorderButtons(index));
        }

        const deleteBtn = document.createElement('button');
        deleteBtn.type = 'button';
        deleteBtn.className = 'item-delete';
        deleteBtn.title = '削除';
        deleteBtn.setAttribute('aria-label', '削除');
        deleteBtn.textContent = '×';
        deleteBtn.onclick = (e) => {
            e.stopPropagation();
            deleteItem(item.id);
        };
        div.appendChild(deleteBtn);
    }

    // mouseenter は再描画後に止まったカーソル下でも発火し、キー操作の選択を奪うため mousemove で追う
    div.onmousemove = () => {
        selection.setSelectedIndex(index, false);
        scheduleTextHoverPreview(item, div);
    };
    div.onmouseleave = hideTextHoverPreview;
    div.onclick = () => select(item.id);

    return div;
}

/**
 * 削除の確認ボタン (削除する / キャンセル) を生成する
 */
function createDeleteConfirmButtons(id: string): HTMLDivElement {
    const container = document.createElement('div');
    container.className = 'delete-confirm';

    const confirmBtn = document.createElement('button');
    confirmBtn.type = 'button';
    confirmBtn.className = 'delete-confirm-ok';
    confirmBtn.textContent = '削除する';
    confirmBtn.onclick = (event) => {
        event.stopPropagation();
        deleteItem(id);
    };

    const cancelBtn = document.createElement('button');
    cancelBtn.type = 'button';
    cancelBtn.className = 'delete-confirm-cancel';
    cancelBtn.textContent = 'キャンセル';
    cancelBtn.onclick = (event) => {
        event.stopPropagation();
        cancelPendingDelete();
    };

    container.append(confirmBtn, cancelBtn);
    return container;
}

/**
 * 並べ替えボタン (▲▼) を生成する
 */
function createReorderButtons(index: number): HTMLDivElement {
    const container = document.createElement('div');
    container.className = 'reorder-buttons';

    const buttons: Array<['up' | 'down', string, string]> = [
        ['up', '▲', '上へ移動'],
        ['down', '▼', '下へ移動'],
    ];
    for (const [direction, text, title] of buttons) {
        const button = document.createElement('button');
        button.type = 'button';
        button.className = 'reorder-button';
        button.textContent = text;
        button.title = title;
        button.setAttribute('aria-label', title);
        button.disabled = moveTargetIndex('', index, filtered.length, direction) === null;
        button.onclick = (event) => {
            event.stopPropagation();
            moveAt(index, direction);
        };
        container.appendChild(button);
    }
    return container;
}

/**
 * 「クリップボードを登録」行の DOM 要素を生成する
 */
function createRegisterRow(index: number, query: string): HTMLDivElement {
    const div = document.createElement('div');
    div.className = 'item action' + (index === selection.index ? ' selected' : '');

    div.innerHTML = buildRegisterRowInnerHtml(query, highlightText);

    // mouseenter は再描画後に止まったカーソル下でも発火し、キー操作の選択を奪うため mousemove で追う
    div.onmousemove = () => selection.setSelectedIndex(index, false);
    div.onclick = () => register();
    return div;
}

/**
 * 結果リストを再描画する
 */
function renderList(scrollToSelection: boolean): void {
    hideImageHoverPreview();
    hideTextHoverPreview();
    results.innerHTML = '';
    const query = normalizeQuery(input.value);
    selection.clampSelectedIndex();

    const emptyMessage = emptyListMessage(items.length, filtered.length);
    if (emptyMessage) {
        const empty = document.createElement('div');
        empty.className = 'empty';
        empty.textContent = emptyMessage;
        results.appendChild(empty);
    } else {
        filtered.forEach((item, index) => {
            results.appendChild(createItem(item, index, query));
        });
    }

    results.appendChild(createRegisterRow(filtered.length, query));

    if (scrollToSelection) {
        selection.scrollSelectedIntoView();
    }
}

/**
 * 検索フィルタを適用し、指定したクリップを選択して一覧を再描画する
 *
 * @param previousId - 選択を維持するクリップ ID (登録行は `null`)
 */
function applyFilter(previousId: string | null): void {
    // 一覧が変わると確認待ちの ID が別のクリップを指す恐れがあるため解除する
    pendingDeleteId = null;
    const query = normalizeQuery(input.value);

    filtered = items.filter((item) => itemMatches(item, query));
    selection.index = nextSelectionAfterFilter(previousId, filtered);
    renderList(true);
}

/** 検索フィルタを適用して一覧を再描画する (選択中のクリップを ID で維持する) */
function filter(): void {
    applyFilter(selectedItemId(selection.index, filtered));
}

/**
 * 登録クリップを選択して IPC 送信する
 */
function select(id: string): void {
    postIpc(selectMessage(id));
}

/** クリップボードから新規登録を IPC 送信する */
function register(): void {
    postIpc(registerMessage());
}

/**
 * 登録クリップの削除を要求する
 *
 * 1 回目は行内の確認表示に切り替え、確認待ちの行への 2 回目で削除を IPC 送信する
 */
function deleteItem(id: string): void {
    if (resolveDeleteRequest(pendingDeleteId, id) === 'confirm') {
        pendingDeleteId = id;
        renderList(false);
        return;
    }
    pendingDeleteId = null;
    postIpc(deleteMessage(id));
}

/**
 * 削除の確認待ちを解除する
 *
 * @returns 確認待ちだった場合は `true`
 */
function cancelPendingDelete(): boolean {
    if (pendingDeleteId === null) {
        return false;
    }
    pendingDeleteId = null;
    renderList(false);
    return true;
}

/**
 * 指定行の登録クリップを並べ替える
 *
 * 一覧の再描画後も移動した項目を選択したままにするため、先に選択位置を移動先へ合わせる
 *
 * @returns 移動を要求した場合は `true`
 */
function moveAt(index: number, direction: 'up' | 'down'): boolean {
    const target = moveTargetIndex(normalizeQuery(input.value), index, filtered.length, direction);
    if (target === null) {
        return false;
    }
    const row = filtered[index];
    if (!row) {
        return false;
    }
    selection.index = target;
    postIpc(moveMessage(row.id, direction));
    return true;
}

/**
 * 選択中のクリップのテンプレート展開を切り替える
 *
 * @returns 切り替えを要求した場合は `true`
 */
function toggleSelectedTemplate(): boolean {
    const target = resolveTemplateToggle(selection.index, filtered);
    if (!target) {
        return false;
    }
    postIpc(templateMessage(target.id, target.enabled));
    return true;
}

/**
 * 選択中のクリップの連番を最初に戻す
 *
 * @returns リセットを要求した場合は `true`
 */
function resetSelectedCounter(): boolean {
    const target = resolveCounterReset(selection.index, filtered);
    if (!target) {
        return false;
    }
    postIpc(counterResetMessage(target.id));
    return true;
}

/** 選択中のクリップを削除する */
function deleteSelected(): void {
    const item = filtered[selection.index];
    if (!item) {
        return;
    }
    deleteItem(item.id);
}

/** セレクターを閉じる */
function closeSelector(): void {
    hideImageHoverPreview();
    hideTextHoverPreview();
    closeSelectorWindow();
}

/** Enter キー相当の選択確定処理 */
function activateSelection(): void {
    const action = resolveActivateSelection(selection.index, filtered);
    if (!action) {
        return;
    }
    if (action.type === 'register') {
        register();
        return;
    }
    select(action.id);
}

input.oninput = filter;

/**
 * キーボード入力を処理する
 *
 * Rust WebView から `window.onkeydown(event)` として呼び出す
 */
window.onkeydown = (e: KeyboardEvent) => {
    // 確認待ちの間の Escape は、セレクターを閉じずに確認だけを解除する
    if (e.key === 'Escape' && cancelPendingDelete()) {
        e.preventDefault();
        return;
    }
    // 並べ替えの Ctrl+Shift+↑↓ は選択移動より先に判定する
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && (e.key === 'ArrowUp' || e.key === 'ArrowDown')) {
        if (moveAt(selection.index, e.key === 'ArrowUp' ? 'up' : 'down')) {
            e.preventDefault();
        }
        return;
    }
    if (handleArrowKeys(e, selection.moveSelection)) {
        return;
    }
    if (handleHomeEndKeys(e, () => totalRows(filtered.length), selection.setSelectedIndex)) {
        return;
    }
    if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 't') {
        toggleSelectedTemplate();
        e.preventDefault();
        return;
    }
    if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 'r') {
        resetSelectedCounter();
        e.preventDefault();
        return;
    }
    if (e.key === 'Enter' && e.ctrlKey) {
        register();
        e.preventDefault();
        return;
    }
    if (e.key === 'Enter') {
        activateSelection();
        e.preventDefault();
        return;
    }
    if (
        e.key === 'Delete' &&
        !isRegisterIndex(selection.index, filtered.length) &&
        filtered[selection.index]
    ) {
        const action = resolveDeleteKey(input.value, e.repeat);
        // 検索欄に文字があるときは既定の文字削除に任せる
        if (action === 'text') {
            return;
        }
        if (action === 'delete') {
            deleteSelected();
        }
        e.preventDefault();
        return;
    }
    handleEscapeKey(e, input, filter, closeSelector);
};

/**
 * UI 表示時にフォーカスを当てる
 */
const focusInput: ClipSelectorFocusInput = (nextItems) => {
    items = Array.isArray(nextItems) ? nextItems : [];
    input.value = '';
    // 前回表示時の選択を引き継がず、先頭 (空なら登録行) から始める
    applyFilter(items[0]?.id ?? null);
    focusSearchInput(input);
    notifyShownAfterPaint();
};
// Window.focusInput は画面別の型の交差のため、この画面の型だけで代入できない
window.focusInput = focusInput as Window['focusInput'];

/**
 * 登録後などに一覧だけ更新する
 *
 * サムネイルの完成などプレビューだけの更新では、スクロール位置と削除の確認待ちを保つ
 */
window.refreshItems = (nextItems: ClipSelectorItem[]) => {
    const previous = items;
    items = Array.isArray(nextItems) ? nextItems : [];
    if (!differsOnlyInImages(previous, items)) {
        filter();
        return;
    }

    const query = normalizeQuery(input.value);
    filtered = items.filter((item) => itemMatches(item, query));
    const scrollTop = results.scrollTop;
    renderList(false);
    results.scrollTop = scrollTop;
};
