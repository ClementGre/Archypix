// Guided tour (feature 41 §3.2): coach marks over the live UI, anchored to `[data-tour=<id>]`.
import {useCallback, useEffect, useLayoutEffect, useRef, useState} from 'react'
import {createPortal} from 'react-dom'
import {useLocation, useNavigate} from 'react-router-dom'
import {X} from 'lucide-react'
import {Button} from '@/components/ui/button'
import {useTourStore} from '@/stores/tour'
import {useUIStore} from '@/stores/ui'
import {useIsMobile} from '@/hooks/useMediaQuery'
import {TERMS} from '@/lib/terms'

interface Step {
    /** `data-tour` id; its first visible element is highlighted. */
    anchor: string
    title: string
    body: string
    /** Where the anchor lives, opened first; `menu` is the user menu holding the nav on mobile. */
    panel?: 'left' | 'right' | 'menu'
}

const STEPS: Step[] = [
    {
        anchor: 'left-tabs', panel: 'left', title: 'Your library',
        body: `Tags structure your library. The other tabs list what is ${TERMS.sharedWithMe.toLowerCase()}, what is ${TERMS.sharedByMe.toLowerCase()}, and your ${TERMS.hierarchies.toLowerCase()} for syncing folders over WebDAV.`,
    },
    {
        anchor: 'tag-tree', panel: 'left', title: 'Tags',
        body: 'Click a tag to browse it; its … menu filters the gallery with or without it. Drag pictures onto a tag to file them.',
    },
    {
        anchor: 'grid-header', title: 'View and filters',
        body: 'Pick how sub-tags show, sort and group by date, find pictures missing a date or a place, and open the trash.',
    },
    {
        anchor: 'panel-right', panel: 'right', title: 'Details',
        body: 'The selected pictures’ tags, date, place and sharing. Edit them here, for one picture or many at once.',
    },
    {
        anchor: 'nav-automations', panel: 'menu', title: TERMS.automations,
        body: 'Automations tag new photos for you: the Years calendar, and rules you can turn on, like Videos and Portraits.',
    },
    {
        anchor: 'nav-smart-groups', panel: 'menu', title: TERMS.smartGroups,
        body: 'People, kinds of pictures and trips, learned from your photos. Correct a tag and they learn from it.',
    },
    {
        anchor: 'upload', title: 'Get your photos in',
        body: 'Upload from here, or sync your phone’s camera to the Library’s Camera folder over WebDAV.',
    },
]

/** The anchor's first element on screen, if any. */
function findAnchor(id: string): DOMRect | null {
    for (const el of document.querySelectorAll(`[data-tour="${id}"]`)) {
        const r = el.getBoundingClientRect()
        if (r.width > 0 && r.height > 0) return r
    }
    return null
}

const sameRect = (a: DOMRect | null, b: DOMRect | null) =>
    a === b || (!!a && !!b && a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height)

const CARD_W = 320
const GAP = 10

const clamp = (v: number, min: number, max: number) => Math.max(min, Math.min(v, max))

/** Below the anchor, else above, else beside it, else at the viewport bottom; always inside the viewport. */
function place(rect: DOMRect | null, w: number, h: number, vw: number, vh: number): {left: number, top: number} {
    const centreX = (x: number) => clamp(x - w / 2, GAP, vw - w - GAP)
    const fitY = (y: number) => clamp(y, GAP, vh - h - GAP)
    if (!rect) return {left: centreX(vw / 2), top: fitY(vh / 3)}
    const midX = rect.left + rect.width / 2
    if (rect.bottom + GAP + h <= vh - GAP) return {left: centreX(midX), top: rect.bottom + GAP}
    if (rect.top - GAP - h >= GAP) return {left: centreX(midX), top: rect.top - GAP - h}
    const top = fitY(rect.top + rect.height / 2 - h / 2)
    if (rect.right + GAP + w <= vw - GAP) return {left: rect.right + GAP, top}
    if (rect.left - GAP - w >= GAP) return {left: rect.left - GAP - w, top}
    return {left: centreX(midX), top: vh - h - GAP}
}

export function Tour() {
    const {step, go, stop} = useTourStore()
    const navigate = useNavigate()
    const {pathname} = useLocation()
    const mobile = useIsMobile()
    const current = step === null ? null : STEPS[step]
    const [rect, setRect] = useState<DOMRect | null>(null)
    const card = useRef<HTMLDivElement>(null)
    const [cardH, setCardH] = useState(180)
    const next = useCallback(() => {
        if (step !== null && step + 1 < STEPS.length) go(step + 1)
        else stop()
    }, [step, go, stop])

    // The tour lives on the gallery, where every anchor but the nav is.
    useEffect(() => {
        if (current && pathname !== '/') navigate('/')
    }, [current, pathname, navigate])

    useEffect(() => {
        if (!current) return
        const ui = useUIStore.getState()
        useTourStore.getState().setUserMenu(mobile && current.panel === 'menu')
        if (mobile) {
            if (current.panel === 'left' || current.panel === 'right') ui.openMobileDrawer(current.panel)
            else ui.closeMobileDrawer()
        } else if (current.panel === 'left') ui.setLeftOpen(true)
        else if (current.panel === 'right') ui.setRightOpen(true)
    }, [current, mobile])

    // Follow the anchor and the card height through layout changes (drawers sliding in, panels resizing).
    useLayoutEffect(() => {
        if (!current) return
        let frame = 0
        let last: DOMRect | null = null
        const tick = () => {
            const r = findAnchor(current.anchor)
            if (!sameRect(r, last)) setRect((last = r))
            if (card.current) setCardH(card.current.offsetHeight)
            frame = requestAnimationFrame(tick)
        }
        tick()
        return () => cancelAnimationFrame(frame)
    }, [current])

    useEffect(() => {
        if (step === null) return
        const onKey = (e: KeyboardEvent) => {
            if (e.key === 'Escape') stop()
            else if (e.key === 'ArrowRight') next()
            else if (e.key === 'ArrowLeft' && step > 0) go(step - 1)
        }
        window.addEventListener('keydown', onKey)
        return () => window.removeEventListener('keydown', onKey)
    }, [step, go, stop, next])

    if (step === null || !current) return null

    const width = Math.min(CARD_W, window.innerWidth - 2 * GAP)
    const style = {width, ...place(rect, width, cardH, window.innerWidth, window.innerHeight)}

    // A click outside the card moves on, like Next.
    return createPortal(
        <div data-app-portal className="fixed inset-0 z-[60]" role="dialog" aria-label="Guided tour"
             onClick={(e) => e.target === e.currentTarget && next()}>
            {rect ? (
                <div className="pointer-events-none fixed rounded-md ring-2 ring-primary transition-all"
                     style={{
                         left: rect.left - 4, top: rect.top - 4, width: rect.width + 8, height: rect.height + 8,
                         boxShadow: '0 0 0 9999px rgb(0 0 0 / 0.5)',
                     }}/>
            ) : <div className="pointer-events-none fixed inset-0 bg-black/50"/>}
            <div ref={card} className="fixed rounded-lg border border-border bg-popover p-4 text-popover-foreground shadow-xl"
                 style={style}>
                <div className="mb-1 flex items-start justify-between gap-2">
                    <h3 className="text-sm font-semibold">{current.title}</h3>
                    <button onClick={stop} aria-label="End the tour" className="text-muted-foreground hover:text-foreground">
                        <X className="h-4 w-4"/>
                    </button>
                </div>
                <p className="text-sm text-muted-foreground">{current.body}</p>
                <div className="mt-3 flex items-center justify-between">
                    <span className="text-xs text-muted-foreground">{step + 1} / {STEPS.length}</span>
                    <div className="flex gap-2">
                        {step > 0 && <Button size="sm" variant="ghost" onClick={() => go(step - 1)}>Back</Button>}
                        <Button size="sm" onClick={next}>{step === STEPS.length - 1 ? 'Done' : 'Next'}</Button>
                    </div>
                </div>
            </div>
        </div>,
        document.body,
    )
}
