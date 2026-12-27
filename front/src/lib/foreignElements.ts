// Browser extensions add their own elements to the page (a password manager's save bar). These must
// stay usable while a Radix modal disables, traps focus in and watches everything outside itself.

/** Everything the app itself puts directly under <body>. Our own `createPortal` roots carry `data-app-portal`. */
const OWN = '#root, [data-app-portal], [data-state], [data-radix-popper-content-wrapper], [data-radix-focus-guard]'

const isForeign = (target: EventTarget | null): boolean => {
    const top = target instanceof Element && target.closest('body > *, html > :not(body)')
    return !!top && !top.matches(OWN)
}

/** Call once, before the app renders. */
export function initForeignElements(): void {
    // Radix disables <body>, which everything inherits: disable only our own elements instead.
    const sheet = new CSSStyleSheet()
    sheet.replaceSync(`
        body[style*="pointer-events: none"] { pointer-events: auto !important; }
        body[style*="pointer-events: none"] > :is(${OWN}) { pointer-events: none; }
    `)
    document.adoptedStyleSheets.push(sheet)

    // Radix listens on `document`: <html> is the last stop before it, after the element's own handlers.
    const keep = (e: Event) => {
        if (isForeign(e.target) || (e instanceof FocusEvent && isForeign(e.relatedTarget))) e.stopPropagation()
    }
    for (const type of ['pointerdown', 'click', 'focusin', 'focusout', 'keydown', 'wheel', 'touchstart', 'touchmove']) {
        document.documentElement.addEventListener(type, keep, {passive: true})
    }
}
