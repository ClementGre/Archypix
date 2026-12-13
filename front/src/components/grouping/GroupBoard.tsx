// The group board (feature 40 §16): the model's groups as a tree (concepts), by category (people) or
// as zones and trips (timeline) with covers and counts, the model-wide lists, people suggestions, and
// the board edits — new / rename / merge / hide / delete, timeline place corrections, and setting a
// cover from the selected photo.

import {useMemo, useState} from 'react'
import {
    ArrowDownUp,
    ChevronRight,
    Eye,
    EyeOff,
    GitMerge,
    Hand,
    House,
    ImageIcon,
    Link2,
    MapPinOff,
    MoreHorizontal,
    Pencil,
    Plus,
    Sparkles,
    Split,
    Trash2,
    TriangleAlert,
    Unlink,
    X,
} from 'lucide-react'
import {toast} from 'sonner'
import {Button} from '@/components/ui/button'
import {Input} from '@/components/ui/input'
import {Label} from '@/components/ui/label'
import {Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle} from '@/components/ui/dialog'
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuRadioGroup,
    DropdownMenuRadioItem,
    DropdownMenuSeparator,
    DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import {
    AlertDialog,
    AlertDialogCancel,
    AlertDialogContent,
    AlertDialogDescription,
    AlertDialogFooter,
    AlertDialogHeader,
    AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import {OrientedCoverImage} from '@/components/photos/CoverThumb'
import {GeoNamesCredit} from '@/components/grouping/TimelineGroupInfo'
import {GroupPicker} from '@/components/grouping/GroupPicker'
import {useDismissSuggestion, useGroupingMutations, useMlStatus, useModelSuggestions} from '@/hooks/useGrouping'
import {useWriteTagMetaNow, useTagTree} from '@/hooks/useTags'
import {useSelectionStore} from '@/stores/selection'
import {type PeopleSort, useUIStore} from '@/stores/ui'
import {sortRanked} from '@/lib/tagTree'
import {apiErrorMessage} from '@/api/client'
import type {PlaceCorrection} from '@/api/grouping'
import {
    buildGroupTree,
    categoryOf,
    descendantIds,
    groupName,
    type GroupTreeNode,
    kindCopy,
    type ModelList,
    peopleCategories,
    subtreeIds,
    timelineSections,
    timelineSummary,
} from '@/lib/models'
import {cn, TagPath} from '@/lib/utils'
import type {GroupingModel, HintWho, ModelGroup, ModelKind, ModelSuggestion, TagCover} from '@/lib/types'

/** What the members grid shows: a group's members (or, people, its face-unknown pictures), a
 *  model-wide list, or (null) every member. */
export type BoardPick = { group: string; faceUnknown?: boolean } | ModelList | null

type BoardDialog =
    | { kind: 'new'; parent: ModelGroup | null }
    | { kind: 'rename'; group: ModelGroup; text?: string }
    | { kind: 'merge'; node: GroupTreeNode; into?: string }
    | { kind: 'delete'; group: ModelGroup }

/** The served tag cover at the group's path (explicit → group → recent), else the routine's. */
function useGroupCovers(groups: ModelGroup[]): Map<string, TagCover> {
    const {items} = useTagTree()
    return useMemo(() => {
        const byPath = new Map(items.filter((i) => i.cover).map((i) => [i.path, i.cover!]))
        const out = new Map<string, TagCover>()
        for (const g of groups) {
            const served = g.path ? byPath.get(g.path) : undefined
            if (served) out.set(g.id, served)
            else if (g.cover_picture_id) out.set(g.id, {picture_id: g.cover_picture_id, focus: g.cover_focus, source: 'group'})
        }
        return out
    }, [items, groups])
}

const PEOPLE_SORTS: { value: PeopleSort; label: string }[] = [
    {value: 'count', label: 'Number of pictures'},
    {value: 'name', label: 'Name (A–Z)'},
    {value: 'created', label: 'Date added'},
]

/** People by category in the chosen order, unnamed last (the tag tree's comparator, 34 §7); a single
 *  (default) category shows no header. */
function peopleSections(model: GroupingModel, tree: GroupTreeNode[], sort: PeopleSort): [string | null, GroupTreeNode[]][] {
    const {all} = peopleCategories(model)
    const sorted = sortRanked(tree, {
        name: (n) => groupName(n.group),
        // As the tag payload's `unnamed`: a display name names a person.
        last: (n) => !!n.group.data.unnamed && !n.group.display_name,
        value: sort === 'count' ? (n) => n.group.member_count : sort === 'created' ? (n) => n.group.created_at : undefined,
        desc: sort !== 'name',
    })
    if (all.length === 1) return [[null, sorted]]
    return all
        .map((c): [string, GroupTreeNode[]] => [c, sorted.filter((n) => categoryOf(model, n.group) === c)])
        .filter(([, nodes]) => nodes.length > 0)
}

export function GroupBoard({model, groups, pick, onPick}: {
    model: GroupingModel
    groups: ModelGroup[]
    pick: BoardPick
    onPick: (p: BoardPick) => void
}) {
    const modelId = model.id
    const {data: ml} = useMlStatus()
    const kind = model.kind
    const people = kind === 'people'
    const timeline = kind === 'timeline'
    const copy = kindCopy(kind)
    const tree = useMemo(() => buildGroupTree(groups), [groups])
    const peopleSort = useUIStore((s) => s.peopleSort)
    const setPeopleSort = useUIStore((s) => s.setPeopleSort)
    const sections: [string | null, GroupTreeNode[]][] =
        people ? peopleSections(model, tree, peopleSort) : timeline ? timelineSections(tree) : [[null, tree]]
    const covers = useGroupCovers(groups)
    const [dialog, setDialog] = useState<BoardDialog | null>(null)
    const [open, setOpen] = useState<Record<string, boolean>>({})
    const picked = typeof pick === 'object' && pick ? pick.group : null

    const row = (node: GroupTreeNode, depth: number) => {
        const g = node.group
        const expanded = open[g.id] ?? true
        const cover = covers.get(g.id)
        return (
            <li key={g.id}>
                <div
                    onClick={() => onPick({group: g.id})}
                    className={cn(
                        'group/row flex cursor-pointer items-center gap-2 rounded-md py-1 pr-1 text-sm hover:bg-muted/60',
                        picked === g.id && 'bg-primary/10',
                        g.hidden && 'opacity-60',
                    )}
                    style={{paddingLeft: depth * 16 + 4}}
                >
                    <button
                        onClick={(e) => {
                            e.stopPropagation()
                            setOpen((o) => ({...o, [g.id]: !expanded}))
                        }}
                        className={cn('shrink-0 text-muted-foreground', !node.children.length && 'invisible')}
                        aria-label={expanded ? 'Collapse' : 'Expand'}
                    >
                        <ChevronRight className={cn('h-3.5 w-3.5 transition-transform', expanded && 'rotate-90')}/>
                    </button>
                    {cover ? (
                        <OrientedCoverImage pictureId={cover.picture_id} focus={cover.focus}
                                            className="h-8 w-8 shrink-0 rounded"/>
                    ) : (
                        <span className="flex h-8 w-8 shrink-0 items-center justify-center rounded bg-muted text-muted-foreground">
                            <ImageIcon className="h-3.5 w-3.5"/>
                        </span>
                    )}
                    <span className="min-w-0 flex-1">
                        <span className={cn('block truncate', g.data.unnamed && 'italic text-muted-foreground')}>{groupName(g)}</span>
                        <span className={cn('block truncate text-[10px] text-muted-foreground', !timeline && 'font-mono')}>
                            {timeline ? timelineSummary(g) : g.path ? TagPath.toDisplay(g.path) : g.slug}
                        </span>
                    </span>
                    {g.data.learned && (
                        <Sparkles className="h-3.5 w-3.5 shrink-0 text-primary"
                                  aria-label={`Learned from ${g.data.learned.positives} examples`}/>
                    )}
                    {g.data.conflict && (
                        <TriangleAlert className="h-3.5 w-3.5 shrink-0 text-amber-600 dark:text-amber-500"
                                       aria-label="Bridged with another group: both kept"/>
                    )}
                    {g.data.detached && <Unlink className="h-3.5 w-3.5 shrink-0 text-muted-foreground" aria-label="Out of series"/>}
                    {g.data.manual && <Hand className="h-3.5 w-3.5 shrink-0 text-muted-foreground" aria-label="Made from your tags"/>}
                    {g.hidden && <EyeOff className="h-3.5 w-3.5 shrink-0 text-muted-foreground" aria-label="Hidden"/>}
                    <span className="shrink-0 text-xs tabular-nums text-muted-foreground">{g.member_count}</span>
                    <GroupActions modelId={modelId} group={g} kind={kind}
                                  onDialog={(d) => setDialog(d === 'merge' ? {kind: 'merge', node} : d)}/>
                </div>
                {expanded && node.children.length > 0 && <ul>{node.children.map((c) => row(c, depth + 1))}</ul>}
            </li>
        )
    }

    return (
        <div className="space-y-1">
            <div className="flex items-center justify-between">
                <h3 className="text-xs font-medium uppercase tracking-wide text-muted-foreground">{copy.groups}</h3>
                {people && (
                    <DropdownMenu>
                        <DropdownMenuTrigger asChild>
                            <Button variant="ghost" size="sm" className="h-7 gap-1 text-xs text-muted-foreground">
                                <ArrowDownUp className="h-3.5 w-3.5"/>
                                {PEOPLE_SORTS.find((o) => o.value === peopleSort)?.label}
                            </Button>
                        </DropdownMenuTrigger>
                        <DropdownMenuContent align="end">
                            <DropdownMenuRadioGroup value={peopleSort} onValueChange={(v) => setPeopleSort(v as PeopleSort)}>
                                {PEOPLE_SORTS.map((o) => (
                                    <DropdownMenuRadioItem key={o.value} value={o.value}>{o.label}</DropdownMenuRadioItem>
                                ))}
                            </DropdownMenuRadioGroup>
                        </DropdownMenuContent>
                    </DropdownMenu>
                )}
                {kind === 'concepts' && (
                    <Button variant="ghost" size="sm" className="h-7 gap-1 text-xs" onClick={() => setDialog({kind: 'new', parent: null})}>
                        <Plus className="h-3.5 w-3.5"/> New concept
                    </Button>
                )}
            </div>
            {tree.length === 0 ? (
                <p className="rounded-md border border-dashed px-3 py-6 text-center text-xs text-muted-foreground">
                    {copy.empty}
                    {!!ml?.pending && ` ${ml.pending.toLocaleString()} pictures are still waiting to be processed.`}
                </p>
            ) : (
                sections.map(([header, nodes]) => (
                    <div key={header ?? ''}>
                        {header && <h4 className="mt-2 px-1 text-[11px] font-medium text-muted-foreground">{header}</h4>}
                        <ul>{nodes.map((n) => row(n, 0))}</ul>
                    </div>
                ))
            )}
            {people && <Suggestions modelId={modelId} tree={tree} onDialog={setDialog}/>}
            {copy.lists.map(([list, label]) => (
                <button
                    key={list}
                    onClick={() => onPick(list)}
                    className={cn(
                        'flex w-full items-center gap-2 rounded-md px-1 py-1.5 text-left text-sm text-muted-foreground hover:bg-muted/60',
                        pick === list && 'bg-primary/10 text-foreground',
                    )}
                >
                    <span className="ml-5 italic">{label}</span>
                </button>
            ))}
            {timeline && tree.length > 0 && <GeoNamesCredit/>}
            <BoardDialogs modelId={modelId} kind={kind} groups={groups} dialog={dialog} onClose={() => setDialog(null)}
                          onRemoved={(ids, into) => picked && ids.has(picked) && onPick(into ? {group: into} : null)}/>
        </div>
    )
}

const hintText = (h: HintWho) =>
    'identity' in h ? h.identity.replace(/^@/, '').split(':')[0] : h.name

/** People suggestions (§7.1, §14): accepting opens the board's own merge / rename dialog. */
function Suggestions({modelId, tree, onDialog}: {
    modelId: string
    tree: GroupTreeNode[]
    onDialog: (d: BoardDialog) => void
}) {
    const {data: suggestions = []} = useModelSuggestions(modelId)
    const dismiss = useDismissSuggestion()
    const node = (id: string) => tree.find((n) => n.group.id === id)
    const item = (s: ModelSuggestion) => {
        if (s.kind === 'merge') {
            const [a, b] = [node(s.a), node(s.b)]
            if (!a || !b) return null
            // The smaller person merges into the larger one.
            const [from, into] = a.group.member_count <= b.group.member_count ? [a, b] : [b, a]
            return (
                <>
                    <span className="min-w-0 flex-1">
                        <b>{groupName(a.group)}</b> and <b>{groupName(b.group)}</b> may be the same person
                    </span>
                    <Button variant="ghost" size="sm" className="h-6 px-2 text-xs"
                            onClick={() => onDialog({kind: 'merge', node: from, into: into.group.id})}>
                        <GitMerge className="mr-1 h-3.5 w-3.5"/> Merge…
                    </Button>
                </>
            )
        }
        const g = node(s.group)
        if (!g) return null
        return (
            <span className="min-w-0 flex-1">
                Shared as{' '}
                {s.hints.map((h, i) => (
                    <button key={i} className="mr-1 underline decoration-dotted"
                            onClick={() => onDialog({kind: 'rename', group: g.group, text: hintText(h)})}>
                        {hintText(h)} ({h.count})
                    </button>
                ))}
                — name <b>{groupName(g.group)}</b>?
            </span>
        )
    }
    if (!suggestions.length) return null
    return (
        <div className="mt-2 space-y-1">
            <h4 className="px-1 text-[11px] font-medium text-muted-foreground">Suggestions</h4>
            {suggestions.map((s) => (
                <div key={s.key} className="flex items-center gap-1 rounded-md bg-muted/40 px-2 py-1 text-xs">
                    {item(s)}
                    <Button variant="ghost" size="icon" className="h-6 w-6 shrink-0 text-muted-foreground" aria-label="Dismiss"
                            onClick={() => dismiss.mutate({modelId, key: s.key}, {onError: (e) => toast.error(apiErrorMessage(e))})}>
                        <X className="h-3.5 w-3.5"/>
                    </Button>
                </div>
            ))}
        </div>
    )
}

/** The timeline corrections a group takes (§7.3); list ones are undone under the model's settings. */
function placeCorrections(g: ModelGroup): [PlaceCorrection, string, typeof House][] {
    const {kind, place, detached} = g.data
    const out: [PlaceCorrection, string, typeof House][] = []
    if (place && (kind === 'event' || kind === 'series')) out.push(['zone', 'This place is a zone', House])
    if (place && kind === 'zone') out.push(['not_zone', 'Not a zone', MapPinOff])
    if (place && kind === 'series') out.push(['split_series', 'Split this series', Split])
    if (kind === 'event' && g.parent_id && !detached) out.push(['detach', 'Take out of its series', Unlink])
    if (detached) out.push(['reattach', 'Put back in its series', Link2])
    return out
}

function GroupActions({modelId, group, kind, onDialog}: {
    modelId: string
    group: ModelGroup
    kind: ModelKind
    onDialog: (d: BoardDialog | 'merge') => void
}) {
    const {updateGroup} = useGroupingMutations()
    const setCover = useWriteTagMetaNow()
    const includeIds = useSelectionStore((s) => s.includeIds)
    const query = useSelectionStore((s) => s.query)
    const single = query === null && includeIds.length === 1 ? includeIds[0] : null
    const corrections = placeCorrections(group)

    return (
        <span onClick={(e) => e.stopPropagation()}>
            <DropdownMenu>
                <DropdownMenuTrigger asChild>
                    <Button variant="ghost" size="icon" aria-label={`Actions for ${groupName(group)}`}
                            className="h-6 w-6 text-muted-foreground opacity-0 group-hover/row:opacity-100 data-[state=open]:opacity-100 max-md:opacity-100">
                        <MoreHorizontal className="h-4 w-4"/>
                    </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end">
                    {kind === 'concepts' && (
                        <DropdownMenuItem onSelect={() => onDialog({kind: 'new', parent: group})}>
                            <Plus className="mr-2 h-4 w-4"/> New sub-concept…
                        </DropdownMenuItem>
                    )}
                    <DropdownMenuItem onSelect={() => onDialog({kind: 'rename', group})}>
                        <Pencil className="mr-2 h-4 w-4"/> Rename…
                    </DropdownMenuItem>
                    <DropdownMenuItem onSelect={() => onDialog('merge')}>
                        <GitMerge className="mr-2 h-4 w-4"/> Merge into…
                    </DropdownMenuItem>
                    <DropdownMenuItem
                        onSelect={() => updateGroup.mutate(
                            {modelId, groupId: group.id, body: {hidden: !group.hidden}},
                            {onError: (e) => toast.error(apiErrorMessage(e))},
                        )}
                    >
                        {group.hidden ? <Eye className="mr-2 h-4 w-4"/> : <EyeOff className="mr-2 h-4 w-4"/>}
                        {group.hidden ? 'Show in views' : 'Hide from views'}
                    </DropdownMenuItem>
                    {group.path && single && (
                        <DropdownMenuItem onSelect={() => setCover.mutate({tag_path: group.path!, cover_picture_id: single}, {
                            onSuccess: () => toast.success(`Cover set for ${groupName(group)}`),
                            onError: (e) => toast.error('Could not set the cover', {description: apiErrorMessage(e)}),
                        })}>
                            <ImageIcon className="mr-2 h-4 w-4"/> Use selected photo as cover
                        </DropdownMenuItem>
                    )}
                    {corrections.length > 0 && <DropdownMenuSeparator/>}
                    {corrections.map(([correction, label, Icon]) => (
                        <DropdownMenuItem key={correction} onSelect={() => updateGroup.mutate(
                            {modelId, groupId: group.id, body: {correction}},
                            {
                                onSuccess: () => toast.success(label, {
                                    description: correction === 'detach' || correction === 'reattach'
                                        ? 'The smart group updates shortly.'
                                        : 'The smart group updates shortly. Undo it under Place corrections.',
                                }),
                                onError: (e) => toast.error(apiErrorMessage(e)),
                            },
                        )}>
                            <Icon className="mr-2 h-4 w-4"/> {label}
                        </DropdownMenuItem>
                    ))}
                    <DropdownMenuSeparator/>
                    <DropdownMenuItem className="text-destructive" onSelect={() => onDialog({kind: 'delete', group})}>
                        <Trash2 className="mr-2 h-4 w-4"/> Delete…
                    </DropdownMenuItem>
                </DropdownMenuContent>
            </DropdownMenu>
        </span>
    )
}

function BoardDialogs({modelId, kind, groups, dialog, onClose, onRemoved}: {
    modelId: string
    kind: ModelKind
    groups: ModelGroup[]
    dialog: BoardDialog | null
    onClose: () => void
    /** The removed subtree's ids; `into` is the merge target. */
    onRemoved: (ids: Set<string>, into: string | null) => void
}) {
    const {createGroup, updateGroup, mergeGroup, deleteGroup} = useGroupingMutations()
    const copy = kindCopy(kind)
    const [text, setText] = useState('')
    const [label, setLabel] = useState<string | null>(null)
    const [into, setInto] = useState<string>('')
    const [syncedFor, setSyncedFor] = useState<BoardDialog | null>(null)
    if (dialog !== syncedFor) {
        setSyncedFor(dialog)
        setText(dialog?.kind === 'rename' ? dialog.text ?? groupName(dialog.group) : '')
        setInto(dialog?.kind === 'merge' ? dialog.into ?? '' : '')
        setLabel(null)
    }
    const onError = (e: unknown) => toast.error(apiErrorMessage(e))
    const done = {onSuccess: onClose, onError}
    // A non-Latin name slugifies to `untitled`: the label is editable for that case.
    const slug = dialog?.kind === 'new' && label !== null ? TagPath.slugify(label) : TagPath.slugify(text)
    // Renaming to another group's name (or label) is most likely a merge.
    const typed = text.trim().toLowerCase()
    const twin = dialog?.kind === 'rename' && typed
        ? groups.find((g) => g.id !== dialog.group.id && g.parent_id === dialog.group.parent_id
            && g.data.kind === dialog.group.data.kind && (groupName(g).toLowerCase() === typed || g.slug === slug))
        : undefined

    const submit = () => {
        if (!dialog) return
        if (dialog.kind === 'new') {
            createGroup.mutate({modelId, body: {slug, parent_id: dialog.parent?.id ?? null, prompts: [text.trim()]}}, done)
        } else if (dialog.kind === 'rename') {
            updateGroup.mutate({modelId, groupId: dialog.group.id, body: {name: text.trim()}}, done)
        } else if (dialog.kind === 'merge') {
            const ids = subtreeIds(dialog.node)
            mergeGroup.mutate({modelId, groupId: dialog.node.group.id, into}, {
                onSuccess: () => {
                    onRemoved(ids, into)
                    onClose()
                },
                onError,
            })
        }
    }

    const mergeTargets = dialog?.kind === 'merge'
        ? (() => {
            const inside = subtreeIds(dialog.node)
            // Timeline: an event merges into an event, a zone into a zone…
            return groups.filter((g) => !inside.has(g.id) && g.data.kind === dialog.node.group.data.kind)
        })()
        : []

    return (
        <>
            <Dialog open={!!dialog && dialog.kind !== 'delete'} onOpenChange={(o) => !o && onClose()}>
                <DialogContent>
                    <DialogHeader>
                        <DialogTitle>
                            {dialog?.kind === 'new' && (dialog.parent ? `New concept under ${groupName(dialog.parent)}` : 'New concept')}
                            {dialog?.kind === 'rename' && `Rename ${groupName(dialog.group)}`}
                            {dialog?.kind === 'merge' && `Merge ${groupName(dialog.node.group)} into…`}
                        </DialogTitle>
                    </DialogHeader>
                    {dialog?.kind === 'merge' ? (
                        <div className="space-y-2 text-sm">
                            <div className="rounded-md border">
                                <GroupPicker groups={mergeTargets} selected={into} onPick={(g) => setInto(g.id)}
                                             placeholder={`Search a ${copy.group}…`}/>
                            </div>
                            <p className="text-xs text-muted-foreground">
                                {copy.merge}
                            </p>
                        </div>
                    ) : (
                        <div className="space-y-1.5">
                            <Label htmlFor="group-name">{dialog?.kind === 'new' ? 'Name (also its first prompt)' : 'Name'}</Label>
                            <Input id="group-name" autoFocus value={text} onChange={(e) => setText(e.target.value)}
                                   onKeyDown={(e) => e.key === 'Enter' && text.trim() && submit()}
                                   placeholder={dialog?.kind === 'new' ? 'e.g. receipt' : undefined}/>
                            {dialog?.kind === 'new' ? (
                                <>
                                    <Label htmlFor="group-label" className="text-xs text-muted-foreground">Tag label</Label>
                                    <Input id="group-label" value={label ?? TagPath.slugify(text)} onChange={(e) => setLabel(e.target.value)}
                                           className="h-8 font-mono text-xs"/>
                                </>
                            ) : twin && dialog?.kind === 'rename' && (
                                <div className="flex items-center gap-2 rounded-md bg-muted/50 px-2 py-1.5 text-xs">
                                    <span className="flex-1"><b>{groupName(twin)}</b> already exists: renaming keeps both.</span>
                                    <Button size="sm" variant="outline" className="h-7 text-xs" onClick={() => {
                                        const ids = descendantIds(groups, dialog.group.id)
                                        mergeGroup.mutate({modelId, groupId: dialog.group.id, into: twin.id}, {
                                            onSuccess: () => {
                                                onRemoved(ids, twin.id)
                                                onClose()
                                            },
                                            onError,
                                        })
                                    }}>
                                        <GitMerge className="mr-1 h-3.5 w-3.5"/> Merge into it
                                    </Button>
                                </div>
                            )}
                            {dialog?.kind === 'rename' && dialog.group.path && (
                                <p className="text-xs text-muted-foreground">
                                    Renames the tag everywhere and shows the name as typed. To join another {copy.group}, merge instead.
                                </p>
                            )}
                        </div>
                    )}
                    <DialogFooter>
                        <Button variant="ghost" onClick={onClose}>Cancel</Button>
                        <Button onClick={submit}
                                disabled={dialog?.kind === 'merge' ? !into : !text.trim()}>
                            {dialog?.kind === 'merge' ? 'Merge' : dialog?.kind === 'rename' ? 'Rename' : 'Create'}
                        </Button>
                    </DialogFooter>
                </DialogContent>
            </Dialog>

            <AlertDialog open={dialog?.kind === 'delete'} onOpenChange={(o) => !o && onClose()}>
                <AlertDialogContent>
                    <AlertDialogHeader>
                        <AlertDialogTitle>Delete {dialog?.kind === 'delete' ? groupName(dialog.group) : ''}?</AlertDialogTitle>
                        <AlertDialogDescription>
                            {copy.remove}
                        </AlertDialogDescription>
                    </AlertDialogHeader>
                    <AlertDialogFooter>
                        <AlertDialogCancel>Cancel</AlertDialogCancel>
                        <Button variant="destructive" onClick={() => {
                            if (dialog?.kind !== 'delete') return
                            const ids = descendantIds(groups, dialog.group.id)
                            deleteGroup.mutate({modelId, groupId: dialog.group.id}, {
                                onSuccess: () => {
                                    onRemoved(ids, null)
                                    onClose()
                                },
                                onError,
                            })
                        }}>
                            Delete
                        </Button>
                    </AlertDialogFooter>
                </AlertDialogContent>
            </AlertDialog>
        </>
    )
}
