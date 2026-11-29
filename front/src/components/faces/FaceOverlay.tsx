// The Lightbox faces mode (feature 40 §16): face boxes over the oriented picture, each opening the
// face menu (§10.5), and the picture's face status with its face-unknown people.

import {type ReactNode, useState} from 'react'
import {ImageIcon, Loader2, Pin, UserPlus, UserX, X} from 'lucide-react'
import {toast} from 'sonner'
import {Popover, PopoverContent, PopoverTrigger} from '@/components/ui/popover'
import {Command, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList, CommandSeparator} from '@/components/ui/command'
import {useEditFace, usePeopleGroups, usePictureFaces} from '@/hooks/useGrouping'
import {useWriteTagMetaNow} from '@/hooks/useTags'
import {apiErrorMessage} from '@/api/client'
import {isUnknownFace, orientBox, personName, personNames} from '@/lib/faces'
import {cn, TagPath} from '@/lib/utils'
import type {FaceChoice, FaceView, PictureFaces} from '@/lib/types'

/** Stops a click reaching the Lightbox backdrop (closes it) or the zoom area (pans); portals bubble
 *  through the React tree too. */
const stop = {
    onClick: (e: React.SyntheticEvent) => e.stopPropagation(),
    onPointerDown: (e: React.SyntheticEvent) => e.stopPropagation(),
    onDoubleClick: (e: React.SyntheticEvent) => e.stopPropagation(),
}

/** `Someone`, `Someone_2`… — a label no person has (`Person_N` is discovery's), for a name whose
 *  label is unusable or taken. */
function freeLabel(taken: Set<string>): string {
    if (!taken.has('Someone')) return 'Someone'
    let n = 2
    while (taken.has(`Someone_${n}`)) n++
    return `Someone_${n}`
}

function FaceMenu({pictureId, faces, face, names, onDone}: {
    pictureId: string
    faces: PictureFaces
    face: FaceView
    names: Map<string, string>
    onDone: () => void
}) {
    const {groups} = usePeopleGroups()
    const edit = useEditFace()
    const setCover = useWriteTagMetaNow()
    const setName = useWriteTagMetaNow()
    const [text, setText] = useState('')
    const pick = (person: FaceChoice) =>
        edit.mutate({pictureId, faceId: face.id, person}, {onSuccess: onDone, onError: (e) => toast.error(apiErrorMessage(e))})
    const typed = text.trim()
    const exists = !!typed && groups.some((g) => (names.get(g.id) ?? g.slug).toLowerCase() === typed.toLowerCase())
    // A name that is not a tag label as typed (accents, spaces, non-Latin) gets a free label and the
    // typed name as its display name.
    const createNamed = () => {
        const taken = new Set(groups.map((g) => g.slug))
        const slug = TagPath.slugify(typed)
        const label = slug !== 'untitled' && !taken.has(slug) ? slug : freeLabel(taken)
        edit.mutate({pictureId, faceId: face.id, person: {new: label}}, {
            onSuccess: (res) => {
                onDone()
                if (label === typed) return
                const path = res.faces.find((f) => f.id === face.id)?.person?.path
                if (!path) {
                    toast.info(`Named “${label}”`, {description: `Add a primary people tree to show it as “${typed}”.`})
                    return
                }
                setName.mutate({tag_path: path, display_name: typed},
                    {onError: (e) => toast.error('Could not set the name', {description: apiErrorMessage(e)})})
            },
            onError: (e) => toast.error(apiErrorMessage(e)),
        })
    }
    // Tagged here but on no face: the likeliest picks first.
    const hinted = new Set(faces.face_unknown.map((p) => p.person_id))
    const people = [...groups].sort((a, b) => Number(hinted.has(b.id)) - Number(hinted.has(a.id)))
    const current = face.person

    return (
        <Command className="bg-transparent">
            <div className="border-b px-3 py-2 text-xs text-muted-foreground">
                {current
                    ? <>{personName(names, current)} · {current.how === 'pin' ? 'pinned' : current.how === 'manual' ? 'from your tag' : 'recognised'}</>
                    : face.not_a_person ? 'Marked as not a person' : face.pin?.state === 'hold' ? 'Held: no one is placed here' : 'Nobody yet'}
                {edit.isPending && <Loader2 className="ml-1 inline h-3 w-3 animate-spin"/>}
            </div>
            <CommandInput value={text} onValueChange={setText} placeholder="Who is this?"/>
            <CommandList className="max-h-64">
                <CommandEmpty>{typed ? null : 'No people yet. Type a name.'}</CommandEmpty>
                {typed && !exists && (
                    <CommandGroup>
                        <CommandItem value={`new ${typed}`} onSelect={createNamed}>
                            <UserPlus className="mr-2 h-4 w-4"/> New person “{typed}”
                        </CommandItem>
                    </CommandGroup>
                )}
                <CommandGroup heading="People">
                    {people.map((g) => (
                        <CommandItem key={g.id} value={`${names.get(g.id)} ${g.slug} ${g.id}`} onSelect={() => pick(g.id)}
                                     disabled={current?.person_id === g.id && current.how === 'pin'}>
                            <span className={cn('flex-1 truncate', g.data.unnamed && 'italic')}>{names.get(g.id)}</span>
                            {hinted.has(g.id) && <span className="text-[10px] text-muted-foreground">tagged here</span>}
                        </CommandItem>
                    ))}
                </CommandGroup>
                <CommandSeparator/>
                <CommandGroup>
                    {!face.not_a_person && (
                        <CommandItem value="__not_a_person" onSelect={() => pick('not_a_person')}>
                            <UserX className="mr-2 h-4 w-4"/> Not a person
                        </CommandItem>
                    )}
                    {(face.pin || face.not_a_person) && (
                        <CommandItem value="__unpin" onSelect={() => pick(null)}>
                            <X className="mr-2 h-4 w-4"/> {face.not_a_person ? 'It is a person' : 'Unpin'}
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
            </CommandList>
        </Command>
    )
}

function FaceBox({pictureId, faces, face, names, orientation}: {
    pictureId: string
    faces: PictureFaces
    face: FaceView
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
    return (
        <Popover open={open} onOpenChange={setOpen}>
            <PopoverTrigger asChild>
                <button
                    {...stop}
                    aria-label={label ? `Face: ${label}` : 'Unknown face'}
                    className={cn(
                        'group/face pointer-events-auto absolute rounded-sm border transition-colors hover:border-white',
                        face.person ? 'border-white/90 shadow-[0_0_0_1px_rgba(0,0,0,0.4)]'
                            : isUnknownFace(face) ? 'border-dashed border-amber-400'
                                : face.eligible || face.not_a_person || face.pin ? 'border-dashed border-white/40'
                                    : 'border-dotted border-white/25',
                        open && 'border-primary',
                    )}
                    // `--zoom` (ZoomableArea) keeps the stroke and the label at a constant screen size.
                    style={{
                        left: `${x * 100}%`, top: `${y * 100}%`, width: `${w * 100}%`, height: `${h * 100}%`,
                        borderWidth: 'calc(2px / var(--zoom, 1))',
                    }}
                >
                    {(label || isUnknownFace(face)) && (
                        <span className={cn(
                            'absolute flex max-w-[12rem] items-center gap-0.5 whitespace-nowrap rounded bg-black/70 px-1.5 py-0.5 text-[11px] leading-tight text-white',
                            side === 'left' ? 'left-0' : side === 'right' ? 'right-0' : 'left-1/2 -translate-x-1/2',
                            low ? 'bottom-full mb-1' : 'top-full mt-1',
                            face.person?.how === 'auto' && 'italic text-white/80',
                            !face.person && 'text-white/60',
                        )} style={{scale: 'calc(1 / var(--zoom, 1))', transformOrigin: `${side} ${low ? 'bottom' : 'top'}`}}>
                            {face.pin?.state === 'pinned' && <Pin className="h-2.5 w-2.5 shrink-0"/>}
                            <span className="truncate">{label ?? '?'}</span>
                        </span>
                    )}
                </button>
            </PopoverTrigger>
            <PopoverContent {...stop} className="w-64 p-0" align="start" container={document.fullscreenElement as HTMLElement | null}>
                <FaceMenu pictureId={pictureId} faces={faces} face={face} names={names} onDone={() => setOpen(false)}/>
            </PopoverContent>
        </Popover>
    )
}

/** The boxes, laid over the image's display-aspect box (`OrientedContainImage`'s `overlay`). */
export function FaceOverlay({pictureId, orientation}: { pictureId: string; orientation: number }) {
    const {data: faces} = usePictureFaces(pictureId)
    const {groups} = usePeopleGroups()
    if (!faces) return null
    const names = personNames(groups)
    return (
        <div className="pointer-events-none absolute inset-0">
            {faces.faces.map((f) => (
                <FaceBox key={f.id} pictureId={pictureId} faces={faces} face={f} names={names} orientation={orientation}/>
            ))}
        </div>
    )
}

function Chip({children, muted}: { children: ReactNode; muted?: boolean }) {
    return (
        <span className={cn('rounded-full bg-black/60 px-2 py-0.5 text-xs', muted ? 'text-white/60' : 'text-white')}>{children}</span>
    )
}

/** The picture's face status and face-unknown people, as chips over the viewer's bottom-left. */
export function FaceStatus({pictureId}: { pictureId: string }) {
    const {data: faces, isPending, error} = usePictureFaces(pictureId)
    const {groups} = usePeopleGroups()
    const names = personNames(groups)
    let status: string | null = null
    if (isPending) status = 'Loading faces…'
    else if (error) status = apiErrorMessage(error)
    else if (faces && !faces.analysed) status = 'Not analysed yet'
    else if (faces && !faces.in_scope) status = "Outside the people model's scope"
    else if (faces && faces.faces.length === 0) status = 'No faces found'
    return (
        <div {...stop} className="pointer-events-auto absolute bottom-3 left-3 z-10 flex max-w-[60%] flex-wrap gap-1">
            {status && <Chip muted>{status}</Chip>}
            {faces?.face_unknown.map((p) => <Chip key={p.person_id}>{personName(names, p)} · face unknown</Chip>)}
        </div>
    )
}
