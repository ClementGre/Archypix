import {type ReactNode, useCallback, useEffect, useMemo, useRef, useState} from 'react'
import {createPortal} from 'react-dom'
import {useSwipe} from '@/hooks/useSwipe'
import {useSearchParams} from 'react-router-dom'
import {useQuery} from '@tanstack/react-query'
import {toast} from 'sonner'
import {
    ArchiveRestore,
    ChevronLeft,
    ChevronRight,
    Copy,
    Download,
    Images,
    Loader2,
    Maximize2,
    Minimize2,
    PanelTop,
    RotateCcw,
    RotateCw,
    ScanFace,
    ScanSearch,
    Sparkles,
    Trash2,
    X,
} from 'lucide-react'
import type {PictureDetail, PictureListItem, PictureVariant} from '@/lib/types'
import {apiErrorMessage} from '@/api/client'
import {cn, formatBytes, isAudioMime, isPlayableMedia, isTrashShortcut, isVideoMime} from '@/lib/utils'
import {usePictureSource} from './pictureSource'
import {MediaPlayer} from './MediaPlayer'
import {useCopyPicture, useTrashMutations} from '@/hooks/usePictureEdit'
import {useExifDraft} from '@/hooks/useExifDraft'
import {useSelectionStore} from '@/stores/selection'
import {useUIStore} from '@/stores/ui'
import {bestLoaded, recordImage, useImageCache} from '@/stores/imageCache'
import {carouselVisible, topBarVisible, useLightboxStore} from '@/stores/lightbox'
import {useIsMobile} from '@/hooks/useMediaQuery'
import {usePresignRefresh} from '@/hooks/usePresignRefresh'
import {ConfirmDialog} from '@/components/common/ConfirmDialog'
import {Button} from '@/components/ui/button'
import {FileTypeIcon} from './FileTypeIcon'
import {OrientedContainImage} from './OrientedImage'
import {ZoomableArea} from './ZoomableArea'
import {LightboxCarousel} from './LightboxCarousel'
import {RevealToggle, SensitiveBadge, VeilFill} from './SensitiveVeil'
import {useVeil} from '@/hooks/useSensitive'
import {useFacesEnabled} from '@/hooks/useGrouping'
import {useMoreLikeThis} from '@/hooks/useGalleryParams'
import {FaceOverlay, FaceStatus} from '@/components/faces/FaceOverlay'

// Keyboard shortcuts for the full-screen player (Vidstack `keyTarget="document"`, so they work
// without focusing the player). ArrowLeft/Right are deliberately left unbound — the Lightbox uses
// them to move between pictures; j/l seek instead.
const MEDIA_KEY_SHORTCUTS = {
    togglePaused: 'k Space',
    toggleMuted: 'm',
    toggleFullscreen: 'f',
    togglePictureInPicture: 'i',
    toggleCaptions: 'c',
    seekBackward: 'j J',
    seekForward: 'l L',
    volumeUp: 'ArrowUp',
    volumeDown: 'ArrowDown',
    speedUp: '. >',
    slowDown: ', <',
} as const

/** Still-image viewer: zoom/pan + rotate controls, and the face boxes in faces mode. Rotation
 *  auto-commits (see `useExifDraft`). */
function LightboxImageWithDraft({picture, url, variant, blurhash, placeholderSrc, showRotate, faces, onError}: {
    picture: PictureDetail
    url: string
    variant: PictureVariant
    blurhash?: string | null
    placeholderSrc?: string | null
    showRotate: boolean
    faces: boolean
    onError?: React.ReactEventHandler<HTMLImageElement>
}) {
    const exif = useExifDraft(picture)
    const draftOrientation = exif.draft.orientation ? Number(exif.draft.orientation) : 1

    return (
        <>
            <ZoomableArea resetKey={picture.id}>
                <OrientedContainImage
                    src={url}
                    blurhash={blurhash}
                    placeholderSrc={placeholderSrc}
                    alt={picture.filename ?? ''}
                    orientation={draftOrientation}
                    srcOriented={variant === 'original'}
                    width={picture.width}
                    height={picture.height}
                    onLoad={() => recordImage(picture.id, variant, url, true)}
                    onError={onError}
                    onClick={(e) => e.stopPropagation()}
                    overlay={faces ? <FaceOverlay pictureId={picture.id} orientation={draftOrientation}/> : undefined}
                />
            </ZoomableArea>
            <div
                className={cn(
                    'absolute bottom-4 left-1/2 z-10 flex -translate-x-1/2 items-center gap-2 transition-opacity',
                    showRotate ? 'opacity-100' : 'pointer-events-none opacity-0',
                )}
                onClick={(e) => e.stopPropagation()}
            >
                <button
                    onClick={() => exif.rotate('ccw')}
                    title="Rotate left"
                    aria-label="Rotate left"
                    className="flex h-9 w-9 items-center justify-center rounded-full bg-black/50 text-white hover:bg-black/70"
                >
                    <RotateCcw className="h-5 w-5"/>
                </button>
                <button
                    onClick={() => exif.rotate('cw')}
                    title="Rotate right"
                    aria-label="Rotate right"
                    className="flex h-9 w-9 items-center justify-center rounded-full bg-black/50 text-white hover:bg-black/70"
                >
                    <RotateCw className="h-5 w-5"/>
                </button>
            </div>
        </>
    )
}

/**
 * Video player fitted into the viewer exactly like an image: the box matches the video's aspect
 * ratio (when its dimensions are known) and grows to the largest size that fits the available area
 * (contain). Falls back to a plain full-width player when dimensions are unknown.
 */
function LightboxVideo({src, mime, title, width, height}: {
    src: string
    mime: string | null
    title?: string | null
    width: number | null
    height: number | null
}) {
    const ar = width && height ? width / height : null
    const ref = useRef<HTMLDivElement>(null)
    const [avail, setAvail] = useState({w: 0, h: 0})
    useEffect(() => {
        const el = ref.current
        if (!el) return
        setAvail({w: el.clientWidth, h: el.clientHeight})
        const ro = new ResizeObserver((entries) => {
            const r = entries[0].contentRect
            setAvail({w: r.width, h: r.height})
        })
        ro.observe(el)
        return () => ro.disconnect()
    }, [])

    // Largest box of the video's aspect ratio that fits the available area (contain).
    let box: { width: number; height: number } | null = null
    if (ar && avail.w > 0 && avail.h > 0) {
        let w = avail.w
        let h = w / ar
        if (h > avail.h) {
            h = avail.h
            w = h * ar
        }
        box = {width: w, height: h}
    }

    return (
        <div ref={ref} className="absolute inset-0 flex items-center justify-center" onClick={(e) => e.stopPropagation()}>
            {box ? (
                <div style={{width: box.width, height: box.height}}>
                    <MediaPlayer
                        src={src}
                        mime={mime}
                        title={title}
                        autoPlay
                        aspectRatio={`${width}/${height}`}
                        keyTarget="document"
                        keyShortcuts={MEDIA_KEY_SHORTCUTS}
                        className="h-full w-full"
                    />
                </div>
            ) : (
                // Dimensions unknown — let Vidstack size to the media once loaded.
                <MediaPlayer
                    src={src}
                    mime={mime}
                    title={title}
                    autoPlay
                    keyTarget="document"
                    keyShortcuts={MEDIA_KEY_SHORTCUTS}
                    className="max-h-full w-full max-w-5xl"
                />
            )}
        </div>
    )
}

/** Resolves the picture detail (for rotate) and renders the fitted image. */
function LightboxImage({item, url, variant, loading, showRotate, faces, onError}: {
    item: PictureListItem
    url: string | null
    variant: PictureVariant
    loading: boolean
    showRotate: boolean
    faces: boolean
    onError?: React.ReactEventHandler<HTMLImageElement>
}) {
    const source = usePictureSource()
    const {data: detail} = useQuery({
        queryKey: source.detailKey(item.id),
        queryFn: () => source.getDetail(item.id),
    })
    const mime = detail?.mime_type
    // Faces mode on a video edits the analysed frame: the large thumbnail, not the player.
    const poster = faces && isVideoMime(mime)
    // Media playback needs the original blob, so it is only offered when originals are downloadable.
    const media = isPlayableMedia(mime) && source.canDownload && !poster

    // A lower-res variant already loaded by the browser (from the grid/carousel), shown behind the
    // large/original while it downloads so the viewer never flashes empty.
    const entry = useImageCache((s) => s.entries[item.id])
    const placeholderSrc = useMemo(() => bestLoaded(entry, 'large')?.url ?? null, [entry])

    // Video/audio: play the original inline (autoplay). Its presigned URL is fetched separately —
    // the `large` thumbnail variant (`url` above) is null for a non-thumbnailable media file.
    const {data: mediaUrl} = useQuery({
        queryKey: source.urlKey(item.id, 'original'),
        queryFn: () => source.presign(item.id, 'original'),
        enabled: media,
        staleTime: 10 * 60 * 1000,
    })

    if (media) {
        if (!mediaUrl?.url) {
            return <Loader2 className="h-8 w-8 animate-spin text-white/70" onClick={(e) => e.stopPropagation()}/>
        }
        // Audio: a centred player bar. Video: fills the viewer like an image, keeping its aspect ratio.
        if (isAudioMime(mime)) {
            return (
                <MediaPlayer
                    src={mediaUrl.url}
                    mime={mime ?? null}
                    title={item.filename}
                    autoPlay
                    keyTarget="document"
                    keyShortcuts={MEDIA_KEY_SHORTCUTS}
                    className="w-full max-w-2xl"
                />
            )
        }
        return (
            <LightboxVideo
                src={mediaUrl.url}
                mime={mime ?? null}
                title={item.filename}
                width={item.width}
                height={item.height}
            />
        )
    }

    // Non-image, non-media file (e.g. a PDF): show the file icon + hint, never in an `<img>` — even
    // when original-quality gives a non-null `original` URL. The header's Download still works.
    const nonImage = !!detail && detail.mime_type != null && !detail.mime_type.startsWith('image/') && !poster
    // Resolved with no viewable image (a non-thumbnailable image still pending, or the above) —
    // file icon + hint. While the detail is still loading show a spinner instead of the icon flash.
    if (nonImage || (!loading && !url)) {
        if (!detail) {
            return <Loader2 className="h-8 w-8 animate-spin text-white/70" onClick={(e) => e.stopPropagation()}/>
        }
        return (
            <div className="flex flex-col items-center justify-center gap-3 text-white/70" onClick={(e) => e.stopPropagation()}>
                <FileTypeIcon mime={detail?.mime_type} filename={item.filename} className="h-20 w-20"/>
                <p className="text-sm">No preview available. Use Download to get the original.</p>
            </div>
        )
    }
    // Once detail is loaded, render with rotate controls (owned/editable only). Otherwise (URL still
    // resolving, detail not loaded, or a read-only public view) render the plain image box with the
    // blurhash / reused-thumbnail placeholder.
    if (detail && url && !source.readOnly) {
        return <LightboxImageWithDraft picture={detail} url={url} variant={variant} blurhash={item.blurhash} placeholderSrc={placeholderSrc}
                                       showRotate={showRotate && !poster} faces={faces} onError={onError}/>
    }
    return (
        <OrientedContainImage
            src={url ?? undefined}
            blurhash={item.blurhash}
            placeholderSrc={placeholderSrc}
            alt={item.filename ?? ''}
            orientation={item.orientation}
            srcOriented={variant === 'original'}
            width={item.width}
            height={item.height}
            onLoad={() => url && recordImage(item.id, variant, url, true)}
            onError={onError}
            onClick={(e) => e.stopPropagation()}
            // Kept while the next picture's detail loads (←/→), so the boxes do not blink.
            overlay={faces ? <FaceOverlay pictureId={item.id} orientation={item.orientation ?? 1}/> : undefined}
        />
    )
}

/** Shared style for a square icon button in the lightbox top bar. */
const ICON_BTN = 'flex h-8 w-8 shrink-0 items-center justify-center rounded-md text-white/70 transition-colors hover:bg-white/10 hover:text-white disabled:opacity-50'

/** Its own component: the gallery hooks must not run on the public viewer. */
function MoreLikeThisButton({id}: { id: string }) {
    const moreLikeThis = useMoreLikeThis()
    return (
        <button onClick={() => moreLikeThis(id)} aria-label="More like this" title="More like this" className={ICON_BTN}>
            <ScanSearch className="h-4 w-4"/>
        </button>
    )
}

/** Compact icon toggle used by the top-bar controls; highlighted when `active`. */
function ToggleButton({active, onClick, title, children}: {
    active?: boolean
    onClick: () => void
    title: string
    children: ReactNode
}) {
    return (
        <button
            onClick={onClick}
            aria-label={title}
            aria-pressed={active}
            title={title}
            className={cn(ICON_BTN, active && 'bg-white/15 text-white hover:bg-white/20')}
        >
            {children}
        </button>
    )
}

/**
 * Full-screen carousel viewer. Driven by the `view=<pictureId>` URL param so it
 * is shareable and the back button closes it. Navigates across the items
 * currently loaded in the grid. Clicking the backdrop (outside the image) closes it.
 */
export function Lightbox({items, gridVariant = 'medium', loadMore}: {
    items: PictureListItem[]
    gridVariant?: PictureVariant
    /** Fetch the next grid page — called as the viewer nears the end of the loaded items. */
    loadMore?: () => void
}) {
    const source = usePictureSource()
    const [sp, setSp] = useSearchParams()
    const viewId = sp.get('view')
    const index = viewId ? items.findIndex((i) => i.id === viewId) : -1
    // A picture an edit took out of the list (a face named in a pool grid) stays in view; ←/→ go on
    // from where it sat.
    const [kept, setKept] = useState<{ item: PictureListItem; at: number } | null>(null)
    if (index !== -1 && (kept?.item !== items[index] || kept.at !== index)) setKept({item: items[index], at: index})
    else if (index === -1 && kept && kept.item.id !== viewId) setKept(null)
    const current = index !== -1 ? items[index] : kept?.item ?? null
    const open = !!current
    const at = index !== -1 ? index : kept?.at ?? -1
    const prevItem = at > 0 ? items[at - 1] : undefined
    const nextItem = items[index !== -1 ? at + 1 : at]

    const containerRef = useRef<HTMLDivElement>(null)

    const setView = useCallback(
        (id: string | null) => {
            setSp(
                (prev) => {
                    const next = new URLSearchParams(prev)
                    if (id) next.set('view', id)
                    else next.delete('view')
                    return next
                },
                {replace: true},
            )
        },
        [setSp],
    )

    const select = useSelectionStore((s) => s.select)
    const openMobileDrawer = useUIStore((s) => s.openMobileDrawer)
    const isMobile = useIsMobile()

    // Lightbox chrome state (§ feature request): top-bar / carousel visibility (per fullscreen mode),
    // original-quality (session), and fullscreen tracking.
    const barVisible = useLightboxStore(topBarVisible)
    const carVisible = useLightboxStore(carouselVisible)
    const fullscreen = useLightboxStore((s) => s.fullscreen)
    const originalQuality = useLightboxStore((s) => s.originalQuality)
    const toggleTopBar = useLightboxStore((s) => s.toggleTopBar)
    const toggleCarousel = useLightboxStore((s) => s.toggleCarousel)
    const toggleOriginalQuality = useLightboxStore((s) => s.toggleOriginalQuality)
    const setFullscreen = useLightboxStore((s) => s.setFullscreen)
    const facesMode = useLightboxStore((s) => s.facesMode)
    const setFacesMode = useLightboxStore((s) => s.setFacesMode)
    const facesAllowed = useFacesEnabled() && !source.readOnly

    // When the chrome is hidden (top bar off), each control re-appears while the mouse is near its
    // edge: top → top bar, left/right → nav arrows, bottom → rotate buttons.
    const [edge, setEdge] = useState({top: false, left: false, right: false, bottom: false})
    const onMouseMove = useCallback((e: { clientX: number; clientY: number }) => {
        if (barVisible) return // chrome pinned — nothing to reveal
        const w = window.innerWidth
        const h = window.innerHeight
        const next = {top: e.clientY < 72, left: e.clientX < 96, right: e.clientX > w - 96, bottom: e.clientY > h - 140}
        setEdge((prev) =>
            prev.top === next.top && prev.left === next.left && prev.right === next.right && prev.bottom === next.bottom ? prev : next,
        )
    }, [barVisible])
    const showBar = barVisible || edge.top
    const showLeft = barVisible || edge.left
    const showRight = barVisible || edge.right
    const showRotate = barVisible || edge.bottom

    // Keep the store's fullscreen flag in sync with the browser.
    useEffect(() => {
        const onChange = () => setFullscreen(!!document.fullscreenElement)
        document.addEventListener('fullscreenchange', onChange)
        return () => document.removeEventListener('fullscreenchange', onChange)
    }, [setFullscreen])

    const toggleFullscreen = useCallback(() => {
        if (document.fullscreenElement) void document.exitFullscreen()
        else void containerRef.current?.requestFullscreen().catch(() => {
        })
    }, [])

    // Closing returns to the picture in context: select it so the sidebar shows its specs
    // (and on mobile open that drawer), which is more useful than landing back on the bare grid.
    const close = useCallback(() => {
        if (document.fullscreenElement) void document.exitFullscreen()
        if (viewId) {
            if (source.onCloseFocus) source.onCloseFocus(viewId)
            else {
                select(viewId)
                if (isMobile) openMobileDrawer('right')
            }
        }
        setView(null)
    }, [viewId, source, select, isMobile, openMobileDrawer, setView])
    const goPrev = useCallback(() => {
        if (prevItem) setView(prevItem.id)
    }, [prevItem, setView])
    const goNext = useCallback(() => {
        if (nextItem) setView(nextItem.id)
    }, [nextItem, setView])
    const swipe = useSwipe({onLeft: goNext, onRight: goPrev, onDown: close})

    const {trash, restore} = useTrashMutations()
    const copy = useCopyPicture()

    // Trashing removes the picture from the underlying list — jump to the next picture first (or the
    // previous one if it was last) so the viewer stays open instead of collapsing to -1 and closing.
    const trashAndAdvance = useCallback(() => {
        if (!current) return
        const id = current.id
        const nextId = (nextItem ?? prevItem)?.id
        if (nextId) setView(nextId)
        else close()
        trash.mutate(id)
    }, [current, nextItem, prevItem, setView, close, trash])

    useEffect(() => {
        if (!open || !current) return
        const onKey = (e: KeyboardEvent) => {
            // An open overlay (e.g. the trash confirm dialog) handles Escape/Enter first and
            // prevents default — don't also act on the lightbox in that case.
            if (e.defaultPrevented) return
            const t = e.target as HTMLElement | null
            if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable)) return
            if (e.key === 'Escape') {
                // In fullscreen the browser consumes Escape to exit; only close otherwise.
                if (!document.fullscreenElement) close()
            } else if (e.key === 'ArrowLeft') goPrev()
            else if (e.key === 'ArrowRight') goNext()
                // Delete / ⌘+Backspace trashes the picture currently in view, no confirmation —
            // a deliberate keyboard shortcut doesn't need the mouse-click confirm gate.
            else if (!source.readOnly && !current.deleted_at && isTrashShortcut(e)) {
                e.preventDefault()
                trashAndAdvance()
            }
        }
        window.addEventListener('keydown', onKey)
        return () => window.removeEventListener('keydown', onKey)
    }, [open, current, close, goPrev, goNext, trashAndAdvance, source.readOnly])

    // Page in more items as the viewer approaches the end of what the grid has loaded.
    useEffect(() => {
        if (open && at >= 0 && at >= items.length - 5) loadMore?.()
    }, [open, at, items.length, loadMore])

    // File size lives on the detail (not the list item); reuse the cached detail query.
    const {data: detail} = useQuery({
        queryKey: source.detailKey(current?.id ?? ''),
        queryFn: () => source.getDetail(current!.id),
        enabled: !!current,
    })

    // Faces mode on a video shows its analysed frame (the large thumbnail) instead of the player.
    const media = isPlayableMedia(detail?.mime_type) && source.canDownload
    const video = isVideoMime(detail?.mime_type)
    const facesHere = facesAllowed && (!media || video)

    // The main image variant follows the original-quality toggle: `original` for the full blob,
    // otherwise the `large` thumbnail. `urlData.url` is null for non-thumbnailable formats.
    // Read-only shares without originals must never request the `original` variant (403); cap at `large`.
    const variant: PictureVariant = originalQuality && source.canDownload && !(video && facesHere && facesMode) ? 'original' : 'large'
    // A veiled picture's image is never fetched (feature 38 §3.1).
    const veil = useVeil(current?.id ?? '', current?.sensitive)
    const {data: urlData, refetch: refetchUrl} = useQuery({
        queryKey: source.urlKey(current?.id ?? '', variant),
        queryFn: () => source.presign(current!.id, variant),
        enabled: !!current && veil === 'visible',
        staleTime: 10 * 60 * 1000,
    })
    // Re-presign a fresh URL if the current one expired / 403s while the image was rendered (§10).
    const onImgError = usePresignRefresh(() => void refetchUrl())

    // While a variant switch (original-quality toggle) re-presigns, `urlData` is briefly undefined for
    // the same picture. Keep showing the last URL so the image (and its zoom/pan) never unmounts —
    // scoped to the current id so navigating to another picture still resets as intended. The variant
    // is tracked alongside so `srcOriented` matches what's actually on screen (the kept URL is still
    // the thumbnail until the original resolves), avoiding a brief mis-rotation.
    const shownUrl = useRef<{ id: string; url: string; variant: 'original' | 'large' } | null>(null)
    let url = urlData?.url ?? null
    let shownVariant = variant
    if (current) {
        if (url) shownUrl.current = {id: current.id, url, variant}
        else if (shownUrl.current?.id === current.id) {
            url = shownUrl.current.url
            shownVariant = shownUrl.current.variant
        }
    }

    const showFaces = facesHere && facesMode && veil === 'visible'
    useEffect(() => {
        if (!open || !facesHere) return
        const onKey = (e: KeyboardEvent) => {
            if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey || e.key.toLowerCase() !== 'f') return
            const t = e.target as HTMLElement | null
            if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable)) return
            // While a video plays, Vidstack keeps F for full screen; the top-bar toggle still works.
            const on = useLightboxStore.getState().facesMode
            if (media && !on) return
            setFacesMode(!on)
        }
        window.addEventListener('keydown', onKey)
        return () => window.removeEventListener('keydown', onKey)
    }, [open, facesHere, media, setFacesMode])

    const [downloading, setDownloading] = useState(false)
    const download = async () => {
        if (!current) return
        setDownloading(true)
        try {
            await source.download(current.id, current.filename)
        } catch (e) {
            toast.error('Could not download', {description: apiErrorMessage(e)})
        } finally {
            setDownloading(false)
        }
    }

    if (!open || !current) return null

    const trashed = !!current.deleted_at
    const ownerHandle = current.owner_username
        ? `@${current.owner_username}${current.owner_instance ? `:${current.owner_instance}` : ''}`
        : null
    const meta = [formatBytes(detail?.file_size), current.mime_type].filter(Boolean).join(' · ')

    // Portal to <body> so the viewer paints above the mobile sidebar drawer (rendered inside the
    // app tree); the trash confirm dialog still stacks on top as a later body portal.
    return createPortal(
        <div ref={containerRef} data-app-portal className="fixed inset-0 z-50 flex flex-col bg-black/95" onClick={close} onMouseMove={onMouseMove}>
            {/* Top bar. Pinned → in flow (the image sits below it, never under it); hidden → an
                overlay that slides in on a top-edge hover so revealing it doesn't shift the image. */}
            <div
                onClick={(e) => e.stopPropagation()}
                className={cn(
                    'z-40 flex items-center gap-1 px-3 py-1.5 text-white/90',
                    barVisible
                        ? 'shrink-0 bg-black/70'
                        : cn(
                            'absolute inset-x-0 top-0 bg-gradient-to-b from-black/80 to-transparent pb-6 transition-transform duration-200',
                            showBar ? 'translate-y-0' : '-translate-y-full',
                        ),
                )}
            >
                <div className="flex min-w-0 flex-1 flex-col">
                    <span className="truncate text-sm leading-tight">{current.filename ?? 'Untitled'}</span>
                    {/* One line; size, type and owner only from `sm` up. */}
                    <span className="flex items-center gap-x-2 overflow-hidden whitespace-nowrap text-xs leading-tight text-white/60">
                        <span className="shrink-0">{index !== -1 ? index + 1 : '–'} / {items.length}</span>
                        {meta && <span className="hidden truncate sm:inline">· {meta}</span>}
                        {ownerHandle && <span className="hidden truncate text-white/70 sm:inline">· {ownerHandle}</span>}
                        {trashed && (
                            <span className="rounded bg-destructive/80 px-1 text-[10px] font-medium text-white">In trash</span>
                        )}
                        {!current.owned && current.owner_deleted_at && (
                            <span className="rounded bg-destructive/80 px-1 text-[10px] font-medium text-white">Owner deleting</span>
                        )}
                        {current.sensitive && <SensitiveBadge/>}
                    </span>
                </div>

                <RevealToggle id={current.id} sensitive={current.sensitive} className={ICON_BTN}/>

                {facesHere && (
                    <ToggleButton active={facesMode} onClick={() => setFacesMode(!facesMode)}
                                  title={facesMode ? 'Hide faces (F)' : 'Show faces (F)'}>
                        <ScanFace className="h-4 w-4"/>
                    </ToggleButton>
                )}

                {/* View controls: carousel; original quality, top-bar pin and fullscreen from `sm` up,
                    so a phone keeps room for the filename. */}
                <ToggleButton active={carVisible} onClick={toggleCarousel} title={carVisible ? 'Hide carousel' : 'Show carousel'}>
                    <Images className="h-4 w-4"/>
                </ToggleButton>
                <div className="hidden sm:contents">
                    {source.canDownload && (
                        <ToggleButton active={originalQuality} onClick={toggleOriginalQuality}
                                      title={originalQuality ? 'Original quality: on' : 'Original quality: off'}>
                            <Sparkles className="h-4 w-4"/>
                        </ToggleButton>
                    )}
                    <ToggleButton active={barVisible} onClick={toggleTopBar} title={barVisible ? 'Hide top bar' : 'Pin top bar'}>
                        <PanelTop className="h-4 w-4"/>
                    </ToggleButton>
                    <ToggleButton active={fullscreen} onClick={toggleFullscreen} title={fullscreen ? 'Exit full screen' : 'Full screen'}>
                        {fullscreen ? <Minimize2 className="h-4 w-4"/> : <Maximize2 className="h-4 w-4"/>}
                    </ToggleButton>
                    {(source.canDownload || !source.readOnly) && <div className="mx-1 h-5 w-px bg-white/15"/>}
                </div>

                {source.canDownload && (
                    <button
                        onClick={download}
                        disabled={downloading}
                        aria-label="Download original"
                        title="Download original"
                        className={ICON_BTN}
                    >
                        {downloading ? <Loader2 className="h-4 w-4 animate-spin"/> : <Download className="h-4 w-4"/>}
                    </button>
                )}
                {!source.readOnly && !trashed && <MoreLikeThisButton id={current.id}/>}
                {/* Copy ("rescue") a received picture into your own library (feature 11). */}
                {!source.readOnly && !current.owned && (
                    <button
                        onClick={() => copy.mutate(current.id)}
                        disabled={copy.isPending}
                        aria-label="Copy to my library"
                        title="Copy to my library"
                        className={ICON_BTN}
                    >
                        {copy.isPending ? <Loader2 className="h-4 w-4 animate-spin"/> : <Copy className="h-4 w-4"/>}
                    </button>
                )}
                {!source.readOnly && (trashed ? (
                    <button
                        onClick={() => restore.mutate(current.id)}
                        disabled={restore.isPending}
                        aria-label="Restore"
                        title="Restore"
                        className="flex h-8 shrink-0 items-center gap-1.5 rounded-md px-2 text-sm text-white/80 transition-colors hover:bg-white/10 hover:text-white"
                    >
                        <ArchiveRestore className="h-4 w-4"/>
                        <span className="hidden sm:inline">Restore</span>
                    </button>
                ) : (
                    <ConfirmDialog
                        trigger={
                            <Button
                                variant="ghost"
                                size="icon"
                                aria-label="Move to trash"
                                title="Move to trash"
                                className={cn(ICON_BTN, 'hover:text-white')}
                            >
                                <Trash2 className="h-4 w-4"/>
                            </Button>
                        }
                        title="Move to trash?"
                        description={
                            current.owned
                                ? 'This photo will be hidden and permanently deleted after your retention window. Shared recipients see a deletion warning until then.'
                                : 'This removes the photo from your library locally. The owner\'s copy is unaffected.'
                        }
                        confirmLabel="Move to trash"
                        destructive
                        onConfirm={trashAndAdvance}
                    />
                ))}
                <button onClick={close} aria-label="Close" className={ICON_BTN}>
                    <X className="h-4 w-4"/>
                </button>
            </div>

            {/* Image area (fills; the top bar overlays it, the carousel sits below it). Swipes page or close. */}
            <div className="relative flex min-h-0 flex-1 touch-pinch-zoom items-center justify-center overflow-hidden p-4" {...swipe}>
                <button
                    onClick={(e) => {
                        e.stopPropagation()
                        goPrev()
                    }}
                    disabled={!prevItem}
                    aria-label="Previous"
                    className={cn(
                        'absolute left-2 z-20 rounded-full bg-black/40 p-2 text-white transition-opacity hover:bg-black/60 disabled:opacity-25',
                        showLeft ? 'opacity-100' : 'pointer-events-none opacity-0',
                    )}
                >
                    <ChevronLeft className="h-6 w-6"/>
                </button>

                {veil === 'visible' ? (
                    <LightboxImage item={current} url={url} variant={shownVariant} loading={urlData === undefined}
                                   showRotate={showRotate} faces={showFaces} onError={onImgError}/>
                ) : (
                    <OrientedContainImage
                        alt={current.filename ?? ''}
                        orientation={current.orientation}
                        width={current.width}
                        height={current.height}
                        onClick={(e) => e.stopPropagation()}
                        cover={<VeilFill veil={veil} blurhash={current.blurhash} orientation={current.orientation}
                                         width={current.width} height={current.height} revealId={current.id}/>}
                    />
                )}

                <button
                    onClick={(e) => {
                        e.stopPropagation()
                        goNext()
                    }}
                    disabled={!nextItem}
                    aria-label="Next"
                    className={cn(
                        'absolute right-2 z-20 rounded-full bg-black/40 p-2 text-white transition-opacity hover:bg-black/60 disabled:opacity-25',
                        showRight ? 'opacity-100' : 'pointer-events-none opacity-0',
                    )}
                >
                    <ChevronRight className="h-6 w-6"/>
                </button>
                {showFaces && <FaceStatus pictureId={current.id}/>}
            </div>

            {/* Carousel below the image (in flow, so it never covers it). */}
            {carVisible && (
                <div className="shrink-0 bg-black/40" onClick={(e) => e.stopPropagation()}>
                    <LightboxCarousel items={items} currentId={current.id} gridVariant={gridVariant} onSelect={setView}/>
                </div>
            )}
        </div>,
        document.body,
    )
}
