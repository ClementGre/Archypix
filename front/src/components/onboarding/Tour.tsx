// Guided tour (feature 41 §3.2): coach marks over the live UI, anchored to `[data-tour=<id>]`.
import {useEffect, useLayoutEffect, useState} from 'react'
import {createPortal} from 'react-dom'
import {useLocation, useNavigate} from 'react-router-dom'
import {X} from 'lucide-react'
import {Button} from '@/components/ui/button'
import {useTourStore} from '@/stores/tour'
import {useUIStore} from '@/stores/ui'
import {useIsMobile} from '@/hooks/useMediaQuery'
import {TERMS} from '@/lib/terms'

interface Step {
    /** Tried in order; the first one on screen is highlighted (a nav link, else its mobile menu). */
    anchors: string[]
    title: string
    body: string
    /** The side panel the anchor lives in, opened first. */
    panel?: 'left' | 'right'
}

const STEPS: Step[] = [
    {
        anchors: ['left-tabs'], panel: 'left', title: 'Your library',
        body: `Tags structure your library. The other tabs list what is ${TERMS.sharedWithMe.toLowerCase()}, what is ${TERMS.sharedByMe.toLowerCase()}, and your ${TERMS.hierarchies.toLowerCase()} for syncing folders over WebDAV.`,
    },
    {
        anchors: ['tag-tree'], panel: 'left', title: 'Tags',
        body: 'Click a tag to browse it; its … menu filters the gallery with or without it. Drag pictures onto a tag to file them.',
    },
    {
        anchors: ['grid-header'], title: 'View and filters',
        body: 'Pick how sub-tags show, sort and group by date, find pictures missing a date or a place, and open the trash.',
    },
    {
        anchors: ['panel-right'], panel: 'right', title: 'Details',
        body: 'The selected pictures’ tags, date, place and sharing. Edit them here, for one picture or many at once.',
    },
    {
        anchors: ['nav-automations', 'user-menu'], title: TERMS.automations,
        body: 'Automations tag new photos for you: the Years calendar, and rules you can turn on, like Videos and Portraits.',
    },
    {
        anchors: ['nav-smart-groups', 'user-menu'], title: TERMS.smartGroups,
        body: 'People, kinds of pictures and trips, learned from your photos. Correct a tag and they learn from it.',
    },
    {
        anchors: ['upload'], title: 'Get your photos in',
        body: 'Upload from here, or sync your phone’s camera to the Library’s Camera folder over WebDAV.',
    },
]

/** The first anchor on screen, if any. */
function findAnchor(ids: string[]): DOMRect | null {
    for (const id of ids) {
        for (const el of document.querySelectorAll(`[data-tour="${id}"]`)) {
            const r = el.getBoundingClientRect()
            if (r.width > 0 && r.height > 0) return r
        }
    }
    return null
}

const sameRect = (a: DOMRect | null, b: DOMRect | null) =>
    a === b || (!!a && !!b && a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height)

const CARD_W = 320
const GAP = 10

export function Tour() {
    const {step, go, stop} = useTourStore()
    const navigate = useNavigate()
    const {pathname} = useLocation()
    const mobile = useIsMobile()
    const current = step === null ? null : STEPS[step]
    const [rect, setRect] = useState<DOMRect | null>(null)

    // The tour lives on the gallery, where every anchor but the nav is.
    useEffect(() => {
        if (current && pathname !== '/') navigate('/')
    }, [current, pathname, navigate])

    useEffect(() => {
        if (!current) return
        const ui = useUIStore.getState()
        if (mobile) {
            if (current.panel) ui.openMobileDrawer(current.panel)
            else ui.closeMobileDrawer()
        } else if (current.panel === 'left') ui.setLeftOpen(true)
        else if (current.panel === 'right') ui.setRightOpen(true)
    }, [current, mobile])

    // Follow the anchor through layout changes (drawers sliding in, panels resizing).
    useLayoutEffect(() => {
        if (!current) return
        let frame = 0
        let last: DOMRect | null = null
        const tick = () => {
            const r = findAnchor(current.anchors)
            if (!sameRect(r, last)) setRect((last = r))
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
        const next = () => (step + 1 < STEPS.length ? go(step + 1) : stop())
        window.addEventListener('keydown', onKey)
        return () => window.removeEventListener('keydown', onKey)
    }, [step, go, stop])

    if (step === null || !current) return null
    const last = step === STEPS.length - 1

    // Below the anchor when it fits, else above; centred when the anchor is not on screen.
    const vw = window.innerWidth
    const vh = window.innerHeight
    const width = Math.min(CARD_W, vw - 2 * GAP)
    let style: React.CSSProperties = {width, left: (vw - width) / 2, top: vh / 3}
    if (rect) {
        const left = Math.min(Math.max(GAP, rect.left + rect.width / 2 - width / 2), vw - width - GAP)
        const below = rect.bottom + GAP
        style = below + 180 < vh
            ? {width, left, top: below}
            : {width, left, bottom: Math.max(GAP, vh - rect.top + GAP)}
    }

    return createPortal(
        <div className="fixed inset-0 z-[60]" role="dialog" aria-label="Guided tour">
            {rect ? (
                <div className="pointer-events-none fixed rounded-md ring-2 ring-primary transition-all"
                     style={{
                         left: rect.left - 4, top: rect.top - 4, width: rect.width + 8, height: rect.height + 8,
                         boxShadow: '0 0 0 9999px rgb(0 0 0 / 0.5)',
                     }}/>
            ) : <div className="pointer-events-none fixed inset-0 bg-black/50"/>}
            <div className="fixed rounded-lg border border-border bg-popover p-4 text-popover-foreground shadow-xl"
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
                        <Button size="sm" onClick={() => (last ? stop() : go(step + 1))}>{last ? 'Done' : 'Next'}</Button>
                    </div>
                </div>
            </div>
        </div>,
        document.body,
    )
}
