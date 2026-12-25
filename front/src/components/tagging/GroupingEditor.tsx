import {type ReactNode, useState} from 'react'
import {TERMS} from '@/lib/terms'
import {Link} from 'react-router-dom'
import {ArrowUpRight, ChevronDown, Plus, X} from 'lucide-react'
import {Button} from '@/components/ui/button'
import {Checkbox} from '@/components/ui/checkbox'
import {Input} from '@/components/ui/input'
import {Label} from '@/components/ui/label'
import {NumberInput} from '@/components/ui/number-input'
import {CommandGroup, CommandItem} from '@/components/ui/command'
import {GroupPickerButton} from '@/components/grouping/GroupPicker'
import {
    DropdownMenu,
    DropdownMenuCheckboxItem,
    DropdownMenuContent,
    DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import {TagPathField} from '@/components/tags/TagMetaFields'
import {FaceSizeSelect} from '@/components/grouping/FaceSizeSelect'
import {ModelPicker} from '@/components/grouping/ModelPicker'
import {useGroupingModel, useModelGroups} from '@/hooks/useGrouping'
import {groupName, peopleCategories, rootToWire} from '@/lib/models'
import {cn, TagPath} from '@/lib/utils'
import type {GroupingConfig, GroupingServiceDetail, ModelGroup, TimelineLevel} from '@/lib/types'
import {type ConfigDraft, useReportDraft} from './useReportDraft'

const WHOLE = '__whole__'
const ALL_CONCEPTS = 'All concepts'

/** The model, root and primary switch — shared by the editor and the create dialog. */
export function GroupingBasics({config, onChange}: {
    config: GroupingConfig
    onChange: (patch: Partial<GroupingConfig>) => void
}) {
    const [root, setRoot] = useState(TagPath.toDisplay(config.root))
    return (
        <div className="space-y-3">
            {/* Kind options do not carry over to another model (people-only ones are a 400 on concepts). */}
            <ModelPicker value={config.model_id || null} onChange={(model_id) => onChange({
                model_id, select: undefined, unnamed: undefined, by_category: undefined, faces_per_picture: undefined,
                min_face_size: undefined, layout: undefined, leaf: undefined,
            })}/>
            <TagPathField label="Root tag" value={root} onChange={(v) => {
                setRoot(v)
                onChange({root: rootToWire(v)})
            }}/>
            <label className="flex items-start gap-2 text-sm">
                <Checkbox checked={config.primary ?? false} onCheckedChange={(v) => onChange({primary: v === true})} className="mt-0.5"/>
                <span>
                    {TERMS.mainView}
                    <span className="block text-xs text-muted-foreground">
                        Where your corrections go: your tags under its root teach the smart group, removing one of
                        its tags rejects it. Other views are read-only. At most one per smart group.
                    </span>
                </span>
            </label>
        </div>
    )
}

/** Filtering a primary tree would drop groups its manual tags still name (§8): disabled there. */
export function PrimaryLocked({locked, children}: { locked: boolean; children: ReactNode }) {
    return (
        <fieldset disabled={locked} className={cn('min-w-0 space-y-2', locked && 'opacity-60')}>
            {locked && <p className="text-[11px] text-muted-foreground">Not available for the main view: every group must be represented.</p>}
            {children}
        </fieldset>
    )
}

/** Group ids picked from the model's board. */
function GroupSetField({label, groups, values, onChange}: {
    label: string
    groups: ModelGroup[]
    values: string[]
    onChange: (next: string[]) => void
}) {
    const names = groups.filter((g) => values.includes(g.id)).map(groupName)
    return (
        <div className="space-y-1">
            <Label className="text-xs text-muted-foreground">{label}</Label>
            <GroupPickerButton multiple groups={groups} selected={values} empty="No groups yet." className="w-full"
                               label={names.length ? names.join(', ') : 'None'}
                               onPick={(g) => onChange(values.includes(g.id) ? values.filter((v) => v !== g.id) : [...values, g.id])}/>
        </div>
    )
}

/** Plain names (people categories). */
function NameSetField({label, names, values, onChange}: {
    label: string
    names: string[]
    values: string[]
    onChange: (next: string[]) => void
}) {
    const options = names.map((n) => ({value: n, label: n, short: n}))
    return <SetField label={label} options={options} values={values} onChange={onChange} empty="No categories."/>
}

function SetField({label, options, values, onChange, empty}: {
    label: string
    options: { value: string; label: string; short: string }[]
    values: string[]
    onChange: (next: string[]) => void
    empty: string
}) {
    const names = options.filter((o) => values.includes(o.value)).map((o) => o.short)
    return (
        <div className="space-y-1">
            <Label className="text-xs text-muted-foreground">{label}</Label>
            <DropdownMenu>
                <DropdownMenuTrigger asChild>
                    <Button variant="outline" size="sm" className="h-8 w-full justify-between font-normal">
                        <span className="truncate">{names.length ? names.join(', ') : 'None'}</span>
                        <ChevronDown className="h-3.5 w-3.5 shrink-0 opacity-60"/>
                    </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="start" className="max-h-72 overflow-y-auto">
                    {options.length === 0 && <p className="px-2 py-1.5 text-xs text-muted-foreground">{empty}</p>}
                    {options.map((o) => (
                        <DropdownMenuCheckboxItem
                            key={o.value}
                            checked={values.includes(o.value)}
                            onSelect={(e) => e.preventDefault()}
                            onCheckedChange={(on) => onChange(on ? [...values, o.value] : values.filter((v) => v !== o.value))}
                        >
                            {o.label}
                        </DropdownMenuCheckboxItem>
                    ))}
                </DropdownMenuContent>
            </DropdownMenu>
        </div>
    )
}

const LEVELS: [TimelineLevel, string, string][] = [
    ['year', 'Year', '2024'],
    ['country', 'Country', 'Italy'],
    ['region', 'Region', 'Lazio'],
    ['series', 'Series', 'Rome'],
]

/** Timeline levels above the group, in order, and the leaf (§8). */
function TimelineLayout({config, onChange}: {
    config: GroupingConfig
    onChange: (patch: Partial<GroupingConfig>) => void
}) {
    const layout = config.layout ?? []
    const setLayout = (next: TimelineLevel[]) => onChange({layout: next.length ? next : undefined})
    const label = (l: TimelineLevel) => LEVELS.find(([k]) => k === l)!
    const example = [
        TagPath.toDisplay(config.root || 'Trips'),
        ...layout.flatMap((l) => (l === 'series' && config.leaf === 'series' ? [] : [label(l)[2]])),
        config.leaf === 'series' ? 'Rome' : 'Rome trip',
    ].join(' / ')
    return (
        <div className="space-y-2 rounded-lg border p-3">
            <h4 className="text-xs font-medium text-muted-foreground">Timeline</h4>
            <div className="space-y-1">
                <Label className="text-xs text-muted-foreground">Levels above each event or zone</Label>
                <div className="flex flex-wrap items-center gap-1">
                    {layout.map((l, i) => (
                        <span key={l} className="flex items-center gap-1 rounded bg-muted px-1.5 py-0.5 text-xs">
                            {i > 0 && <span className="text-muted-foreground">/</span>}
                            {label(l)[1]}
                            <button aria-label={`Remove the ${l} level`} className="text-muted-foreground hover:text-foreground"
                                    onClick={() => setLayout(layout.filter((x) => x !== l))}>
                                <X className="h-3 w-3"/>
                            </button>
                        </span>
                    ))}
                    {LEVELS.filter(([k]) => !layout.includes(k)).map(([k, name]) => (
                        <Button key={k} variant="ghost" size="sm" className="h-6 gap-0.5 px-1.5 text-xs text-muted-foreground"
                                onClick={() => setLayout([...layout, k])}>
                            <Plus className="h-3 w-3"/> {name}
                        </Button>
                    ))}
                </div>
                <p className="font-mono text-[11px] text-muted-foreground">{example}</p>
                <p className="text-[11px] text-muted-foreground">
                    Zones get no year; an event outside a series skips the series level. Rename a year or a place level
                    with its display name only.
                </p>
            </div>
            <label className="flex items-start gap-2">
                <Checkbox checked={config.leaf === 'series'} className="mt-0.5"
                          onCheckedChange={(v) => onChange({leaf: v === true ? 'series' : undefined})}/>
                <span>
                    One tag per series
                    <span className="block text-xs text-muted-foreground">
                        Tags a recurring place as a whole instead of each of its events.
                    </span>
                </span>
            </label>
        </div>
    )
}

type TreeSelect = NonNullable<GroupingConfig['select']>

/** Timeline selection: kinds, minimum span, abroad only (§8). */
function TimelineSelect({select, onChange}: { select: TreeSelect; onChange: (patch: TreeSelect) => void }) {
    const kinds = select.kinds ?? ['events', 'zones']
    const toggle = (k: 'events' | 'zones', on: boolean) => {
        const next = on ? [...kinds, k] : kinds.filter((x) => x !== k)
        onChange({kinds: next.length === 2 ? undefined : next})
    }
    return (
        <div className="space-y-2">
            <div className="flex flex-wrap gap-x-4 gap-y-1">
                {([['events', 'Events and series'], ['zones', 'Zones']] as const).map(([k, name]) => (
                    <label key={k} className="flex items-center gap-1.5">
                        <Checkbox checked={kinds.includes(k)} disabled={kinds.length === 1 && kinds.includes(k)}
                                  onCheckedChange={(v) => toggle(k, v === true)}/>
                        {name}
                    </label>
                ))}
            </div>
            <div className="flex items-center gap-2 text-xs text-muted-foreground">
                Events spanning at least
                <NumberInput min={0} value={select.min_days ?? ''} placeholder="any" className="h-8 w-20 text-xs"
                             onChange={(e) => onChange({min_days: e.target.value === '' ? undefined : Math.max(0, Math.round(Number(e.target.value)))})}/>
                days
            </div>
            <label className="flex items-start gap-2">
                <Checkbox checked={select.abroad_only ?? false} className="mt-0.5"
                          onCheckedChange={(v) => onChange({abroad_only: v === true || undefined})}/>
                <span>
                    Abroad only
                    <span className="block text-xs text-muted-foreground">In another country than your main zone's.</span>
                </span>
            </label>
        </div>
    )
}

/** Type editor of a `grouping` service (feature 40 §8): generic options, plus the kind's. */
export function GroupingEditor({service, onDraft}: { service: GroupingServiceDetail; onDraft: (d: ConfigDraft) => void }) {
    const serverKey = JSON.stringify(service.config)
    const [draft, setDraft] = useState<GroupingConfig>(service.config)
    const [syncedKey, setSyncedKey] = useState(serverKey)
    if (serverKey !== syncedKey) {
        setDraft(service.config)
        setSyncedKey(serverKey)
    }
    const set = (patch: Partial<GroupingConfig>) => setDraft((d) => ({...d, ...patch}))
    // Empty choices are dropped, so clearing one leaves `select` absent and the draft clean.
    const setSelect = (patch: NonNullable<GroupingConfig['select']>) => {
        const next = {...draft.select, ...patch}
        if (!next.include?.length) delete next.include
        if (!next.exclude?.length) delete next.exclude
        if (!next.subtree) delete next.subtree
        if (!next.categories?.length) delete next.categories
        if (!next.kinds?.length) delete next.kinds
        if (!next.min_days) delete next.min_days
        if (!next.abroad_only) delete next.abroad_only
        set({select: Object.keys(next).length ? next : undefined})
    }
    useReportDraft(onDraft, draft, JSON.stringify(draft) !== serverKey)

    const {data: model} = useGroupingModel(draft.model_id || null)
    const {data: groups = []} = useModelGroups(draft.model_id || null)
    const select = draft.select ?? {}
    const subtree = groups.find((g) => g.id === select.subtree)
    const people = model?.kind === 'people'
    const timeline = model?.kind === 'timeline'
    const faces = draft.faces_per_picture ?? {}
    const setFaces = (patch: { min?: number; max?: number }) => {
        const next = {...faces, ...patch}
        if (next.min == null) delete next.min
        if (next.max == null) delete next.max
        set({faces_per_picture: Object.keys(next).length ? next : undefined})
    }
    const bound = (v: string) => (v === '' ? undefined : Math.max(0, Math.round(Number(v)) || 0))
    const primary = draft.primary ?? false
    // Becoming primary drops the filters (the server clears them, and the tree gates, too).
    const setBasics = (patch: Partial<GroupingConfig>) => set(patch.primary
        ? {
            ...patch, faces_per_picture: undefined, min_face_size: undefined, min_group_size: undefined, unnamed: undefined,
            select: draft.select?.subtree ? {subtree: draft.select.subtree} : undefined,
        }
        : patch)

    return (
        <div className="space-y-4 text-sm">
            <div className="flex items-center justify-between gap-2">
                <h3 className="text-xs font-medium uppercase tracking-wide text-muted-foreground">View</h3>
                {draft.model_id && (
                    <Button asChild variant="ghost" size="sm" className="h-7 gap-1 text-xs">
                        <Link to={`/models/${draft.model_id}`}>Open smart group <ArrowUpRight className="h-3.5 w-3.5"/></Link>
                    </Button>
                )}
            </div>
            <GroupingBasics key={syncedKey} config={draft} onChange={setBasics}/>

            <div className="grid gap-3 sm:grid-cols-2">
                <div className="space-y-1">
                    <Label className="text-xs text-muted-foreground">Bucket for the rest</Label>
                    <Input
                        value={draft.unmatched ?? ''}
                        onChange={(e) => set({unmatched: e.target.value.replace(/[^A-Za-z0-9_]/g, '_') || undefined})}
                        placeholder="None, e.g. Other"
                        className="h-8 font-mono text-xs"
                    />
                    <p className="text-[11px] text-muted-foreground">Tags in-scope pictures with nothing under the root.</p>
                </div>
                <PrimaryLocked locked={primary}>
                    <div className="space-y-1">
                        <Label className="text-xs text-muted-foreground">Minimum group size</Label>
                        <NumberInput
                            min={1}
                            value={draft.min_group_size ?? 1}
                            onChange={(e) => set({min_group_size: Math.max(1, Number(e.target.value) || 1)})}
                            className="h-8 text-xs"
                        />
                        <p className="text-[11px] text-muted-foreground">Smaller groups produce no tag.</p>
                    </div>
                </PrimaryLocked>
            </div>

            {people && (
                <div className="space-y-2 rounded-lg border p-3">
                    <h4 className="text-xs font-medium text-muted-foreground">People</h4>
                    <PrimaryLocked locked={primary}>
                        <label className="flex items-start gap-2">
                            <Checkbox checked={draft.unnamed ?? true} onCheckedChange={(v) => set({unnamed: v === true ? undefined : false})} className="mt-0.5"/>
                            <span>
                                Unnamed people
                                <span className="block text-xs text-muted-foreground">Also tags the people it found that you have not named yet, under a placeholder name until you name them.</span>
                            </span>
                        </label>
                        <div className="space-y-1">
                            <Label className="text-xs text-muted-foreground">Faces on the picture</Label>
                            <div className="flex items-center gap-2 text-xs text-muted-foreground">
                                <NumberInput min={0} value={faces.min ?? ''} placeholder="any" className="h-8 w-20 text-xs"
                                             onChange={(e) => setFaces({min: bound(e.target.value)})}/>
                                to
                                <NumberInput min={0} value={faces.max ?? ''} placeholder="any" className="h-8 w-20 text-xs"
                                             onChange={(e) => setFaces({max: bound(e.target.value)})}/>
                            </div>
                            <p className="text-[11px] text-muted-foreground">E.g. 1 to 1 for a view of portraits. Shows only people on a face.</p>
                        </div>
                        <FaceSizeSelect value={draft.min_face_size} onChange={(min_face_size) => set({min_face_size})}/>
                    </PrimaryLocked>
                    <label className="flex items-start gap-2">
                        <Checkbox checked={draft.by_category ?? false} onCheckedChange={(v) => set({by_category: v === true || undefined})}
                                  className="mt-0.5"/>
                        <span>
                            By category
                            <span className="block text-xs text-muted-foreground">One level per category: root / Family / Alice.</span>
                        </span>
                    </label>
                </div>
            )}

            {timeline && <TimelineLayout config={draft} onChange={set}/>}

            <div className="space-y-2 rounded-lg border p-3">
                <h4 className="text-xs font-medium text-muted-foreground">Selection</h4>
                {/* The subtree roots the tree's paths (layout), so a primary keeps it. */}
                {!people && !timeline && (
                    <div className="space-y-1">
                        <Label className="text-xs text-muted-foreground">Under concept</Label>
                        <GroupPickerButton groups={groups} selected={select.subtree} className="w-full text-xs"
                                           onPick={(g) => setSelect({subtree: g.id})} placeholder="Search concepts…"
                                           label={subtree ? groupName(subtree) : ALL_CONCEPTS}>
                            {(close) => (
                                <CommandGroup>
                                    <CommandItem value={WHOLE} onSelect={() => {
                                        setSelect({subtree: undefined})
                                        close()
                                    }}>{ALL_CONCEPTS}</CommandItem>
                                </CommandGroup>
                            )}
                        </GroupPickerButton>
                    </div>
                )}
                <PrimaryLocked locked={primary}>
                    {people ? (
                        <NameSetField label="Only these categories" names={peopleCategories(model).all} values={select.categories ?? []}
                                      onChange={(categories) => setSelect({categories})}/>
                    ) : timeline && <TimelineSelect select={select} onChange={setSelect}/>}
                    <div className="grid gap-2 sm:grid-cols-2">
                        <GroupSetField label="Only these groups" groups={groups} values={select.include ?? []}
                                       onChange={(include) => setSelect({include})}/>
                        <GroupSetField label="Leave out" groups={groups} values={select.exclude ?? []}
                                       onChange={(exclude) => setSelect({exclude})}/>
                    </div>
                    <p className="text-[11px] text-muted-foreground">
                        Hidden groups produce no tag unless listed in “Only these groups”.
                    </p>
                </PrimaryLocked>
            </div>
        </div>
    )
}
