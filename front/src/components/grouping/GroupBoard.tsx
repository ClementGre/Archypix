// The group board (feature 40 §16): the model's groups as a tree (concepts) or by category (people)
// with covers and counts, the model-wide lists, and the board edits — new / rename / merge / hide /
// delete, and setting a cover from the selected photo.

import {useMemo, useState} from 'react'
import {
    ChevronRight,
    Eye,
    EyeOff,
    GitMerge,
    ImageIcon,
    MoreHorizontal,
    Pencil,
    Plus,
    Sparkles,
    Trash2,
} from 'lucide-react'
import {toast} from 'sonner'
import {Button} from '@/components/ui/button'
import {Input} from '@/components/ui/input'
import {Label} from '@/components/ui/label'
import {Select, SelectContent, SelectItem, SelectTrigger, SelectValue} from '@/components/ui/select'
import {Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle} from '@/components/ui/dialog'
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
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
import {useGroupingMutations} from '@/hooks/useGrouping'
import {useWriteTagMetaNow, useTagTree} from '@/hooks/useTags'
import {useSelectionStore} from '@/stores/selection'
import {apiErrorMessage} from '@/api/client'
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
} from '@/lib/models'
import {cn, TagPath} from '@/lib/utils'
import type {GroupingModel, ModelGroup, TagCover} from '@/lib/types'

/** What the members grid shows: a group's members (or, people, its face-unknown pictures), a
 *  model-wide list, or (null) every member. */
export type BoardPick = { group: string; faceUnknown?: boolean } | ModelList | null

type BoardDialog =
    | { kind: 'new'; parent: ModelGroup | null }
    | { kind: 'rename'; group: ModelGroup }
    | { kind: 'merge'; node: GroupTreeNode }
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

/** People by category, named before unnamed; a single (default) category shows no header. */
function peopleSections(model: GroupingModel, tree: GroupTreeNode[]): [string | null, GroupTreeNode[]][] {
    const {all} = peopleCategories(model)
    const sorted = [...tree].sort((a, b) => Number(!!a.group.data.unnamed) - Number(!!b.group.data.unnamed))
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
    const people = model.kind === 'people'
    const copy = kindCopy(model.kind)
    const tree = useMemo(() => buildGroupTree(groups), [groups])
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
                        <span className="block truncate font-mono text-[10px] text-muted-foreground">
                            {g.path ? TagPath.toDisplay(g.path) : g.slug}
                        </span>
                    </span>
                    {g.data.learned && (
                        <Sparkles className="h-3.5 w-3.5 shrink-0 text-primary"
                                  aria-label={`Learned from ${g.data.learned.positives} examples`}/>
                    )}
                    {g.hidden && <EyeOff className="h-3.5 w-3.5 shrink-0 text-muted-foreground" aria-label="Hidden"/>}
                    <span className="shrink-0 text-xs tabular-nums text-muted-foreground">{g.member_count}</span>
                    <GroupActions modelId={modelId} group={g} people={people}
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
                {!people && (
                    <Button variant="ghost" size="sm" className="h-7 gap-1 text-xs" onClick={() => setDialog({kind: 'new', parent: null})}>
                        <Plus className="h-3.5 w-3.5"/> New concept
                    </Button>
                )}
            </div>
            {tree.length === 0 ? (
                <p className="rounded-md border border-dashed px-3 py-6 text-center text-xs text-muted-foreground">{copy.empty}</p>
            ) : people ? (
                peopleSections(model, tree).map(([category, nodes]) => (
                    <div key={category ?? ''}>
                        {category && <h4 className="mt-2 px-1 text-[11px] font-medium text-muted-foreground">{category}</h4>}
                        <ul>{nodes.map((n) => row(n, 0))}</ul>
                    </div>
                ))
            ) : (
                <ul>{tree.map((n) => row(n, 0))}</ul>
            )}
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
            <BoardDialogs modelId={modelId} people={people} groups={groups} dialog={dialog} onClose={() => setDialog(null)}
                          onRemoved={(ids, into) => picked && ids.has(picked) && onPick(into ? {group: into} : null)}/>
        </div>
    )
}

function GroupActions({modelId, group, people, onDialog}: {
    modelId: string
    group: ModelGroup
    people: boolean
    onDialog: (d: BoardDialog | 'merge') => void
}) {
    const {updateGroup} = useGroupingMutations()
    const setCover = useWriteTagMetaNow()
    const includeIds = useSelectionStore((s) => s.includeIds)
    const query = useSelectionStore((s) => s.query)
    const single = query === null && includeIds.length === 1 ? includeIds[0] : null

    return (
        <span onClick={(e) => e.stopPropagation()}>
            <DropdownMenu>
                <DropdownMenuTrigger asChild>
                    <Button variant="ghost" size="icon" aria-label={people ? 'Person actions' : 'Concept actions'}
                            className="h-6 w-6 text-muted-foreground opacity-0 group-hover/row:opacity-100 data-[state=open]:opacity-100 max-md:opacity-100">
                        <MoreHorizontal className="h-4 w-4"/>
                    </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end">
                    {!people && (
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
                        {group.hidden ? 'Show in trees' : 'Hide from trees'}
                    </DropdownMenuItem>
                    {group.path && single && (
                        <DropdownMenuItem onSelect={() => setCover.mutate({tag_path: group.path!, cover_picture_id: single}, {
                            onSuccess: () => toast.success(`Cover set for ${groupName(group)}`),
                            onError: (e) => toast.error('Could not set the cover', {description: apiErrorMessage(e)}),
                        })}>
                            <ImageIcon className="mr-2 h-4 w-4"/> Use selected photo as cover
                        </DropdownMenuItem>
                    )}
                    <DropdownMenuSeparator/>
                    <DropdownMenuItem className="text-destructive" onSelect={() => onDialog({kind: 'delete', group})}>
                        <Trash2 className="mr-2 h-4 w-4"/> Delete…
                    </DropdownMenuItem>
                </DropdownMenuContent>
            </DropdownMenu>
        </span>
    )
}

function BoardDialogs({modelId, people, groups, dialog, onClose, onRemoved}: {
    modelId: string
    people: boolean
    groups: ModelGroup[]
    dialog: BoardDialog | null
    onClose: () => void
    /** The removed subtree's ids; `into` is the merge target. */
    onRemoved: (ids: Set<string>, into: string | null) => void
}) {
    const {createGroup, updateGroup, mergeGroup, deleteGroup} = useGroupingMutations()
    const copy = kindCopy(people ? 'people' : 'concepts')
    const [text, setText] = useState('')
    const [label, setLabel] = useState<string | null>(null)
    const [into, setInto] = useState<string>('')
    const [syncedFor, setSyncedFor] = useState<BoardDialog | null>(null)
    if (dialog !== syncedFor) {
        setSyncedFor(dialog)
        setText(dialog?.kind === 'rename' ? dialog.group.slug : '')
        setInto('')
        setLabel(null)
    }
    const onError = (e: unknown) => toast.error(apiErrorMessage(e))
    const done = {onSuccess: onClose, onError}
    // A non-Latin name slugifies to `untitled`: the label is editable for that case.
    const slug = dialog?.kind === 'new' && label !== null ? TagPath.slugify(label) : TagPath.slugify(text)

    const submit = () => {
        if (!dialog) return
        if (dialog.kind === 'new') {
            createGroup.mutate({modelId, body: {slug, parent_id: dialog.parent?.id ?? null, prompts: [text.trim()]}}, done)
        } else if (dialog.kind === 'rename') {
            updateGroup.mutate({modelId, groupId: dialog.group.id, body: {slug}}, done)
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
            return groups.filter((g) => !inside.has(g.id))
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
                            <Select value={into} onValueChange={setInto}>
                                <SelectTrigger className="h-8"><SelectValue placeholder={`Choose a ${copy.group}`}/></SelectTrigger>
                                <SelectContent>
                                    {mergeTargets.map((g) => (
                                        <SelectItem key={g.id} value={g.id}>{g.path ? TagPath.toDisplay(g.path) : groupName(g)}</SelectItem>
                                    ))}
                                </SelectContent>
                            </Select>
                            <p className="text-xs text-muted-foreground">
                                {copy.merge}
                            </p>
                        </div>
                    ) : (
                        <div className="space-y-1.5">
                            <Label htmlFor="group-name">{dialog?.kind === 'new' ? 'Name (also its first prompt)' : 'Tag label'}</Label>
                            <Input id="group-name" autoFocus value={text} onChange={(e) => setText(e.target.value)}
                                   onKeyDown={(e) => e.key === 'Enter' && text.trim() && submit()}
                                   placeholder={dialog?.kind === 'new' ? 'e.g. receipt' : undefined}/>
                            {dialog?.kind === 'new' ? (
                                <>
                                    <Label htmlFor="group-label" className="text-xs text-muted-foreground">Tag label</Label>
                                    <Input id="group-label" value={label ?? TagPath.slugify(text)} onChange={(e) => setLabel(e.target.value)}
                                           className="h-8 font-mono text-xs"/>
                                </>
                            ) : text.trim() && <p className="font-mono text-[11px] text-muted-foreground">Tag label: {slug}</p>}
                            {dialog?.kind === 'rename' && dialog.group.path && (
                                <p className="text-xs text-muted-foreground">
                                    Renames the tag everywhere. A label already taken by a sibling merges into it.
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
