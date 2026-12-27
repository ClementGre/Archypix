import {useEffect, useRef} from 'react'
import {matches, type Shortcut, type ShortcutId, SHORTCUTS} from '@/lib/shortcuts'

/** Returns false when it had nothing to do: the key goes on to the next binding, or the browser. */
type Handler = (e: KeyboardEvent) => unknown
export type Bindings = Partial<Record<ShortcutId, Handler | false | null>>

const mounted: { current: Bindings }[] = []

const SEQUENCE_MS = 1200
let prefix = {key: '', at: 0}

/** A dialog, menu or popover takes the keyboard for itself. */
const overlayOpen = () => !!document.querySelector(
    ':is([role=dialog], [role=alertdialog]):not([data-state=closed]), :is([role=menu], [role=listbox])[data-state=open]',
)

const isTyping = (t: EventTarget | null) => t instanceof HTMLElement
    && (t.isContentEditable || t.matches('textarea, select, input:not([type=checkbox], [type=radio], [type=range], [type=button])'))

function onKeyDown(e: KeyboardEvent) {
    if (e.defaultPrevented || e.isComposing || ['Shift', 'Control', 'Alt', 'Meta'].includes(e.key)) return
    const lead = Date.now() - prefix.at < SEQUENCE_MS ? prefix.key : ''
    prefix = {key: '', at: 0}
    if (overlayOpen()) return
    const typing = isTyping(e.target)
    const viewer = mounted.some((m) => Object.entries(m.current)
        .some(([id, run]) => run && SHORTCUTS[id as ShortcutId].scope === 'viewer'))

    const hits = (s: Shortcut) => s.keys.some((k) => {
        const [first, second] = k.split(' ')
        return second ? lead === first && matches(e, second) : !lead && matches(e, first)
    })
    const usable = (Object.entries(SHORTCUTS) as [ShortcutId, Shortcut][])
        .filter(([, s]) => (!typing || s.typing) && !(viewer && s.scope === 'gallery'))

    for (const [id, s] of usable) {
        if (!hits(s) || (e.repeat && !s.repeat)) continue
        let done = false
        for (const m of [...mounted].reverse()) {
            const run = m.current[id]
            if (!run || run(e) === false) continue
            done = true
            if (!s.every) break
        }
        if (done) return e.preventDefault()
    }
    const starts = !e.repeat && usable.some(([, s]) => s.keys.some((k) => k.includes(' ') && matches(e, k.split(' ')[0])))
    if (starts) prefix = {key: e.key.toLowerCase(), at: Date.now()}
}

/** Bind shortcuts of the registry while the component is mounted; a falsy handler leaves its one unbound. */
export function useShortcuts(bindings: Bindings) {
    const latest = useRef(bindings)
    useEffect(() => {
        latest.current = bindings
    })
    useEffect(() => {
        if (!mounted.length) window.addEventListener('keydown', onKeyDown)
        mounted.push(latest)
        return () => {
            mounted.splice(mounted.indexOf(latest), 1)
            if (!mounted.length) window.removeEventListener('keydown', onKeyDown)
        }
    }, [])
}

/** ⌘/Ctrl+S for a Save button: `can` mirrors its enabled state. A null `save` leaves the key to the browser. */
export function useSaveShortcut(save: (() => unknown) | null, can: boolean) {
    const latest = useRef({save, can})
    useEffect(() => {
        latest.current = {save, can}
    })
    const busy = useRef(false)
    useShortcuts({
        save: save && (() => {
            // A field settles its text on blur; save what it settled to, then give the focus back.
            const field = document.activeElement
            if (field instanceof HTMLElement) field.blur()
            setTimeout(() => {
                if (field instanceof HTMLElement && field.isConnected && isTyping(field)) field.focus({preventScroll: true})
                if (!latest.current.can || busy.current) return
                busy.current = true
                void Promise.resolve(latest.current.save?.()).finally(() => {
                    busy.current = false
                })
            })
        }),
    })
}
