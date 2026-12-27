// The Lightbox faces mode (feature 40 §16): face boxes over the oriented picture, each opening the
// face menu (§10.5), drawing a face the detector missed, and the picture's face status and tools.

import {type PointerEvent as ReactPointerEvent, type ReactNode, useRef, useState} from 'react'
import {ImageIcon, Loader2, Pin, SquareDashedMousePointer, UserX, X} from 'lucide-react'
import {toast} from 'sonner'
import {Popover, PopoverAnchor, PopoverContent, PopoverTrigger} from '@/components/ui/popover'
import {CommandGroup, CommandItem, CommandSeparator} from '@/components/ui/command'
import {Button} from '@/components/ui/button'
import {AcceptPerson} from './AcceptPerson'
import {GroupPicker} from '@/components/grouping/GroupPicker'
import {useDrawFace, useEditFace, useFlagUnknownFaces, useGroupingMutations, usePeopleGroups, usePictureFaces} from '@/hooks/useGrouping'
import {useWriteTagMetaNow} from '@/hooks/useTags'
import {useLightboxStore} from '@/stores/lightbox'
import {apiErrorMessage} from '@/api/client'
import {isRestFace, isUnknownFace, likelyPerson, orientBox, personName, personNames, unorientBox} from '@/lib/faces'
import {groupName, FACES_OUT_OF_SCOPE} from '@/lib/models'
import {cn, TagPath} from '@/lib/utils'
import type {FaceChoice, FaceView, ModelGroup, PictureFaces} from '@/lib/types'
import {TERMS} from '@/lib/terms'
/** Stops a click reaching the Lightbox backdrop (closes it) or the zoom area (pans); portals bubble
 *  through the React tree too. */
const stop = {
    onClick: (e: React.SyntheticEvent) => e.stopPropagation(),
    onPointerDown: (e: React.SyntheticEvent) => e.stopPropagation(),
    onDoubleClick: (e: React.SyntheticEvent) => e.stopPropagation(),
}

type Person = string | { new: string }

/** Choosing someone else for a face on an auto-named person: rename / merge it, or this face only. */
function AutoNamedChoice({from, person, target, clash, busy, onWhole, onMerge, onFace}: {
    from: ModelGroup
    person: Person
    target: ModelGroup | undefined
    /** A person whose label the new name would take: merging into them is offered too. */
    clash: ModelGroup | undefined
    busy: boolean
    onWhole: () => void
    onMerge: (into: string) => void
    onFace: () => void
}) {
    const to = typeof person === 'string' ? (target ? groupName(target) : '…') : person.new
    // One span child: the Button's flex gap would split the label's text nodes, and long names must wrap.
    const choice = 'h-auto min-h-8 w-full justify-start whitespace-normal py-1.5 text-left text-xs'
    return (
        <div className="space-y-2 break-words p-3 text-xs">
            <p><i>{groupName(from)}</i> was found automatically ({from.member_count} picture{from.member_count === 1 ? '' : 's'}).</p>
            {clash && (
                <Button size="sm" className={choice} autoFocus disabled={busy} onClick={() => onMerge(clash.id)}>
                    <span className="min-w-0">Merge <i>{groupName(from)}</i> into {groupName(clash)}</span>
                </Button>
            )}
            <Button size="sm" variant={clash ? 'outline' : 'default'} className={choice} autoFocus={!clash}
                    disabled={busy} onClick={onWhole}>
                <span className="min-w-0">{typeof person === 'string' ? 'Merge' : 'Rename'} <i>{groupName(from)}</i> {typeof person === 'string' ? 'into' : 'to'} {to}</span>
            </Button>
            <Button size="sm" variant="outline" className={choice} disabled={busy} onClick={onFace}>
                <span className="min-w-0">Only this face → {typeof person === 'string' ? to : `new person ${to}`}</span>
            </Button>
        </div>
    )
}

/** The person picker of a face, or of a face being drawn (`face` null, `bbox` raw). */
function FaceMenu({pictureId, faces, face, bbox, names, onDone}: {
    pictureId: string
    faces: PictureFaces
    face: FaceView | null
    bbox?: number[]
    names: Map<string, string>
    onDone: () => void
}) {
    const {model, groups} = usePeopleGroups()
    const edit = useEditFace()
    const draw = useDrawFace()
    const {updateGroup, mergeGroup} = useGroupingMutations()
    const setCover = useWriteTagMetaNow()
    const [pending, setPending] = useState<Person | null>(null)
    const onError = (e: unknown) => toast.error(apiErrorMessage(e))
    const current = face?.person ?? null
    const auto = current ? groups.find((g) => g.id === current.person_id && g.data.unnamed) : undefined

    const write = (person: FaceChoice) => {
        const typed = person && typeof person === 'object' ? person.new : null
        const onSuccess = (res: PictureFaces) => {
            onDone()
            // Without a primary tree a name has no path to be shown under.
            const placed = res.faces.find((f) => f.person?.slug && typed && !f.person.path && f.person.slug !== typed)
            if (placed) toast.info(`Named “${placed.person!.slug}”`, {description: `Add a ${TERMS.mainView.toLowerCase()} to people to show it as “${typed}”.`})
        }
        if (face) edit.mutate({pictureId, faceId: face.id, person}, {onSuccess, onError})
        else if (person && person !== 'not_a_person') draw.mutate({pictureId, bbox: bbox!, person}, {onSuccess, onError})
    }
    const pick = (person: Person) => {
        if (auto && person !== auto.id) setPending(person)
        else write(person)
    }
    const merge = (into: string) => auto && model
        && mergeGroup.mutate({modelId: model.id, groupId: auto.id, into}, {onSuccess: onDone, onError})
    const whole = () => {
        if (!pending || !auto || !model) return
        if (typeof pending === 'string') merge(pending)
        else updateGroup.mutate({modelId: model.id, groupId: auto.id, body: {name: pending.new}}, {onSuccess: onDone, onError})
    }

    if (pending && auto) {
        const clash = typeof pending === 'string' ? undefined
            : groups.find((g) => g.id !== auto.id && !g.parent_id && g.slug === TagPath.slugify(pending.new))
        return <AutoNamedChoice from={auto} person={pending} target={groups.find((g) => g.id === pending)} clash={clash}
                                busy={mergeGroup.isPending || updateGroup.isPending || edit.isPending}
                                onWhole={whole} onMerge={merge} onFace={() => write(pending)}/>
    }
    // The likeliest picks first: people tagged here but on no face, then the closest faces.
    const hinted = new Set(faces.face_unknown.map((p) => p.person_id))
    const closest = (face?.suggestions ?? []).map((s) => s.person_id)
    const rank = (id: string) => (hinted.has(id) ? -1 : closest.includes(id) ? closest.indexOf(id) : closest.length)
    const people = [...groups].sort((a, b) => rank(a.id) - rank(b.id))
    const badge = (id: string) => (hinted.has(id) ? 'tagged here' : closest.includes(id) ? 'looks like' : null)

    return (
        <>
            <div className="border-b px-3 py-2 text-xs text-muted-foreground">
                {!face ? 'New face'
                    : current ? <>{personName(names, current)} · {face.drawn ? 'drawn' : current.how === 'pin' ? 'pinned' : current.how === 'manual' ? 'from your tag' : 'recognised'}</>
                        : face.not_a_person ? 'Marked as not a person' : face.pin?.state === 'hold' ? 'Held: no one is placed here' : 'Nobody yet'}
                {(edit.isPending || draw.isPending) && <Loader2 className="ml-1 inline h-3 w-3 animate-spin"/>}
            </div>
            <GroupPicker groups={people} heading="People" placeholder="Who is this?" empty="No people yet. Type a name."
                         selected={face?.pin?.person_id ?? undefined}
                         onPick={(g) => pick(g.id)} onCreate={(name) => pick({new: name})} createLabel="New person"
                         disabled={(g) => current?.person_id === g.id && current.how === 'pin'}
                         badge={(g) => badge(g.id) && <span className="text-[10px] text-muted-foreground">{badge(g.id)}</span>}>
                {face && (
                    <>
                        <CommandSeparator/>
                        <CommandGroup>
                            {!face.not_a_person && !face.drawn && (
                                <CommandItem value="__not_a_person" onSelect={() => write('not_a_person')}>
                                    <UserX className="mr-2 h-4 w-4"/> Not a person
                                </CommandItem>
                            )}
                            {(face.pin || face.not_a_person) && (
                                <CommandItem value="__unpin" onSelect={() => write(null)}>
                                    <X className="mr-2 h-4 w-4"/> {face.drawn ? 'Remove this face' : face.not_a_person ? 'It is a person' : 'Unpin'}
                                </CommandItem>
                            )}
                            {current?.path && (
                                <CommandItem value="__cover" onSelect={() => setCover.mutate(
                                    {tag_path: current.path!, cover_picture_id: pictureId, cover_focus: face.bbox},
                                    {
                                        onSuccess: () => {
                                            toast.success(`Cover set for ${personName(names, current)}`)
                                            onDone()
                                        },
                                        onError: (e) => toast.error('Could not set the cover', {description: apiErrorMessage(e)}),
                                    },
                                )}>
                                    <ImageIcon className="mr-2 h-4 w-4"/> Use as cover
                                </CommandItem>
                            )}
                        </CommandGroup>
                    </>
                )}
            </GroupPicker>
        </>
    )
}

const container = () => document.fullscreenElement as HTMLElement | null

function FaceBox({pictureId, faces, face, likely, names, orientation}: {
    pictureId: string
    faces: PictureFaces
    face: FaceView
    /** Offered beside the box in place of its `?`. */
    likely: ModelGroup | null
    names: Map<string, string>
    orientation: number
}) {
    const [open, setOpen] = useState(false)
    const [x, y, w, h] = orientBox(face.bbox, orientation)
    const label = face.person ? personName(names, face.person) : face.not_a_person ? 'Not a person' : face.pin?.state === 'hold' ? 'Held' : null
    const low = y + h > 0.88
    // Near a side the label hugs that edge instead of being clipped by the image box.
    const cx = x + w / 2
    const side = cx < 0.2 ? 'left' : cx > 0.8 ? 'right' : 'center'
    const tag = {
        className: cn(
            'absolute flex items-center gap-0.5 whitespace-nowrap rounded bg-black/70 px-1.5 py-0.5 text-[11px] leading-tight',
            side === 'left' ? 'left-0' : side === 'right' ? 'right-0' : 'left-1/2 -translate-x-1/2',
            low ? 'bottom-full mb-1' : 'top-full mt-1',
        ),
        // `--zoom` (ZoomableArea) keeps the label and the stroke at a constant screen size.
        style: {scale: 'calc(1 / var(--zoom, 1))', transformOrigin: `${side} ${low ? 'bottom' : 'top'}`},
    }
    return (
        <div className="absolute" style={{left: `${x * 100}%`, top: `${y * 100}%`, width: `${w * 100}%`, height: `${h * 100}%`}}>
            <Popover open={open} onOpenChange={setOpen}>
                <PopoverTrigger asChild>
                    <button
                        {...stop}
                        aria-label={label ? `Face: ${label}` : 'Unknown face'}
                        className={cn(
                            'pointer-events-auto absolute inset-0 rounded-sm border transition-colors hover:border-white',
                            face.person ? 'border-white/90 shadow-[0_0_0_1px_rgba(0,0,0,0.4)]'
                                : isUnknownFace(face) ? 'border-dashed border-amber-400'
                                    : face.eligible || face.not_a_person || face.pin ? 'border-dashed border-white/40'
                                        : 'border-dotted border-white/25',
                            open && 'border-primary',
                        )}
                        style={{borderWidth: 'calc(2px / var(--zoom, 1))'}}
                    >
                        {!likely && (label || isUnknownFace(face)) && (
                            <span className={cn(
                                tag.className, 'max-w-[12rem] text-white',
                                face.person?.how === 'auto' && 'italic text-white/80',
                                !face.person && 'text-white/60',
                            )} style={tag.style}>
                                {face.pin?.state === 'pinned' && <Pin className="h-2.5 w-2.5 shrink-0"/>}
                                <span className="truncate">{label ?? '?'}</span>
                            </span>
                        )}
                    </button>
                </PopoverTrigger>
                <PopoverContent {...stop} className="w-64 p-0" align="start" container={container()}>
                    <FaceMenu pictureId={pictureId} faces={faces} face={face} names={names} onDone={() => setOpen(false)}/>
                </PopoverContent>
            </Popover>
            {likely && (
                <AcceptPerson pictureId={pictureId} faceId={face.id} person={likely} {...stop} style={tag.style}
                              className={cn(tag.className, 'pointer-events-auto z-[1] max-w-[9rem] text-amber-200 hover:z-[2] hover:bg-black hover:text-white max-md:py-1.5')}/>
            )}
        </div>
    )
}

type Box = [number, number, number, number]

/** Drag a rectangle (displayed frame) to draw a face, then pick its person. */
function DrawLayer({pictureId, faces, names, orientation}: {
    pictureId: string
    faces: PictureFaces
    names: Map<string, string>
    orientation: number
}) {
    const setDrawing = useLightboxStore((s) => s.setDrawingFace)
    const ref = useRef<HTMLDivElement>(null)
    const start = useRef<[number, number] | null>(null)
    const [box, setBox] = useState<Box | null>(null)
    const [picking, setPicking] = useState(false)
    const at = (e: ReactPointerEvent): [number, number] => {
        const r = ref.current!.getBoundingClientRect()
        const c = (v: number) => Math.min(1, Math.max(0, v))
        return [c((e.clientX - r.left) / r.width), c((e.clientY - r.top) / r.height)]
    }
    const span = (a: [number, number], b: [number, number]): Box =>
        [Math.min(a[0], b[0]), Math.min(a[1], b[1]), Math.abs(a[0] - b[0]), Math.abs(a[1] - b[1])]
    const done = () => {
        setBox(null)
        setPicking(false)
        setDrawing(false)
    }
    return (
        <div ref={ref} {...stop} className="pointer-events-auto absolute inset-0 cursor-crosshair touch-none"
             onPointerDown={(e) => {
                 e.stopPropagation()
                 if (picking) return
                 e.currentTarget.setPointerCapture(e.pointerId)
                 start.current = at(e)
                 setBox([...start.current, 0, 0])
             }}
             onPointerMove={(e) => start.current && setBox(span(start.current, at(e)))}
             onPointerUp={() => {
                 start.current = null
                 if (box && box[2] > 0.01 && box[3] > 0.01) setPicking(true)
                 else setBox(null)
             }}>
            {box && (
                <Popover open={picking} onOpenChange={(o) => !o && done()}>
                    <PopoverAnchor asChild>
                        <div className="absolute rounded-sm border-2 border-dashed border-primary"
                             style={{left: `${box[0] * 100}%`, top: `${box[1] * 100}%`, width: `${box[2] * 100}%`, height: `${box[3] * 100}%`}}/>
                    </PopoverAnchor>
                    <PopoverContent {...stop} className="w-64 p-0" align="start" container={container()}>
                        <FaceMenu pictureId={pictureId} faces={faces} face={null} bbox={unorientBox(box, orientation)} names={names} onDone={done}/>
                    </PopoverContent>
                </Popover>
            )}
        </div>
    )
}

/** The boxes, laid over the image's display-aspect box (`OrientedContainImage`'s `overlay`). */
export function FaceOverlay({pictureId, orientation}: { pictureId: string; orientation: number }) {
    const {data: faces} = usePictureFaces(pictureId)
    const {groups} = usePeopleGroups()
    const drawing = useLightboxStore((s) => s.drawingFace)
    if (!faces) return null
    const names = personNames(groups)
    return (
        <div className="pointer-events-none absolute inset-0">
            {faces.faces.map((f) => (
                <FaceBox key={f.id} pictureId={pictureId} faces={faces} face={f} likely={likelyPerson(f, groups)} names={names} orientation={orientation}/>
            ))}
            {drawing && faces.analysed && <DrawLayer pictureId={pictureId} faces={faces} names={names} orientation={orientation}/>}
        </div>
    )
}

function Chip({children, muted}: { children: ReactNode; muted?: boolean }) {
    return (
        <span className={cn('rounded-full bg-black/60 px-2 py-0.5 text-xs', muted ? 'text-white/60' : 'text-white')}>{children}</span>
    )
}

const TOOL = 'flex items-center gap-1 rounded-full bg-black/60 px-2 py-0.5 text-xs text-white hover:bg-black/80 disabled:opacity-40'

/** The picture's face status and face-unknown people, with the face tools, over the viewer's
 *  bottom-left. */
export function FaceStatus({pictureId}: { pictureId: string }) {
    const {data: faces, isPending, error} = usePictureFaces(pictureId)
    const {groups} = usePeopleGroups()
    const drawing = useLightboxStore((s) => s.drawingFace)
    const setDrawing = useLightboxStore((s) => s.setDrawingFace)
    const flag = useFlagUnknownFaces()
    const names = personNames(groups)
    const rest = faces?.faces.filter(isRestFace).length ?? 0
    let status: string | null = null
    if (isPending) status = 'Loading faces…'
    else if (error) status = apiErrorMessage(error)
    else if (faces && !faces.analysed) status = 'Not processed yet'
    else if (faces && !faces.in_scope) status = FACES_OUT_OF_SCOPE
    else if (faces && faces.faces.length === 0) status = 'No faces found'
    return (
        <div {...stop} className="pointer-events-auto absolute bottom-3 left-3 z-10 flex max-w-[60%] flex-wrap gap-1">
            {faces?.analysed && (
                <>
                    <button className={cn(TOOL, drawing && 'bg-primary hover:bg-primary')} onClick={() => setDrawing(!drawing)}
                            title="Drag a box on the picture around a face the detector missed">
                        <SquareDashedMousePointer className="h-3.5 w-3.5"/> {drawing ? 'Drag a box…' : 'Draw a face'}
                    </button>
                    <button className={TOOL} disabled={!rest || flag.isPending}
                            onClick={() => flag.mutate({pictureId}, {onError: (e) => toast.error(apiErrorMessage(e))})}
                            title="Mark every face nobody is on as not a person">
                        <UserX className="h-3.5 w-3.5"/> Rest not people{rest ? ` (${rest})` : ''}
                    </button>
                </>
            )}
            {status && <Chip muted>{status}</Chip>}
            {faces?.face_unknown.map((p) => <Chip key={p.person_id}>{personName(names, p)} · face unknown</Chip>)}
        </div>
    )
}
