import {useState} from 'react'
import {Link} from 'react-router-dom'
import {ArrowUpRight, ChevronDown} from 'lucide-react'
import {Button} from '@/components/ui/button'
import {Checkbox} from '@/components/ui/checkbox'
import {Input} from '@/components/ui/input'
import {Label} from '@/components/ui/label'
import {NumberInput} from '@/components/ui/number-input'
import {Select, SelectContent, SelectItem, SelectTrigger, SelectValue} from '@/components/ui/select'
import {
    DropdownMenu,
    DropdownMenuCheckboxItem,
    DropdownMenuContent,
    DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import {TagPathField} from '@/components/tags/TagMetaFields'
import {ModelPicker} from '@/components/grouping/ModelPicker'
import {useGroupingModel, useModelGroups} from '@/hooks/useGrouping'
import {groupName, peopleCategories, rootToWire} from '@/lib/models'
import {TagPath} from '@/lib/utils'
import type {GroupingConfig, GroupingServiceDetail, ModelGroup} from '@/lib/types'
import {type ConfigDraft, useReportDraft} from './useReportDraft'

const WHOLE = '__whole__'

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
            })}/>
            <TagPathField label="Root tag" value={root} onChange={(v) => {
                setRoot(v)
                onChange({root: rootToWire(v)})
            }}/>
            <label className="flex items-start gap-2 text-sm">
                <Checkbox checked={config.primary ?? false} onCheckedChange={(v) => onChange({primary: v === true})} className="mt-0.5"/>
                <span>
                    Primary tree
                    <span className="block text-xs text-muted-foreground">
                        The model's editable tree: your tags under its root teach the model, removing one of its
                        tags rejects it. Other trees are read-only views. At most one per model.
                    </span>
                </span>
            </label>
        </div>
    )
}

/** Group ids picked from the model's board. */
function GroupSetField({label, groups, values, onChange}: {
    label: string
    groups: ModelGroup[]
    values: string[]
    onChange: (next: string[]) => void
}) {
    const options = groups.map((g) => ({value: g.id, label: g.path ? TagPath.toDisplay(g.path) : groupName(g), short: groupName(g)}))
    return <SetField label={label} options={options} values={values} onChange={onChange} empty="No groups yet."/>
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
        set({select: Object.keys(next).length ? next : undefined})
    }
    useReportDraft(onDraft, draft, JSON.stringify(draft) !== serverKey)

    const {data: model} = useGroupingModel(draft.model_id || null)
    const {data: groups = []} = useModelGroups(draft.model_id || null)
    const select = draft.select ?? {}
    const people = model?.kind === 'people'
    const faces = draft.faces_per_picture ?? {}
    const setFaces = (patch: { min?: number; max?: number }) => {
        const next = {...faces, ...patch}
        if (next.min == null) delete next.min
        if (next.max == null) delete next.max
        set({faces_per_picture: Object.keys(next).length ? next : undefined})
    }
    const bound = (v: string) => (v === '' ? undefined : Math.max(0, Math.round(Number(v)) || 0))

    return (
        <div className="space-y-4 text-sm">
            <div className="flex items-center justify-between gap-2">
                <h3 className="text-xs font-medium uppercase tracking-wide text-muted-foreground">Tree</h3>
                {draft.model_id && (
                    <Button asChild variant="ghost" size="sm" className="h-7 gap-1 text-xs">
                        <Link to={`/models/${draft.model_id}`}>Open model <ArrowUpRight className="h-3.5 w-3.5"/></Link>
                    </Button>
                )}
            </div>
            <GroupingBasics key={syncedKey} config={draft} onChange={set}/>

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
            </div>

            {people && (
                <div className="space-y-2 rounded-lg border p-3">
                    <h4 className="text-xs font-medium text-muted-foreground">People</h4>
                    <label className="flex items-start gap-2">
                        <Checkbox checked={draft.unnamed ?? true} onCheckedChange={(v) => set({unnamed: v === true ? undefined : false})} className="mt-0.5"/>
                        <span>
                            Unnamed people
                            <span className="block text-xs text-muted-foreground">Tags the people the model found but you have not named (Person_N).</span>
                        </span>
                    </label>
                    <label className="flex items-start gap-2">
                        <Checkbox checked={draft.by_category ?? false} onCheckedChange={(v) => set({by_category: v === true || undefined})}
                                  className="mt-0.5"/>
                        <span>
                            By category
                            <span className="block text-xs text-muted-foreground">One level per category: root / Family / Alice.</span>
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
                        <p className="text-[11px] text-muted-foreground">E.g. 1 to 1 for a tree of portraits. Shows only people on a face.</p>
                    </div>
                </div>
            )}

            <div className="space-y-2 rounded-lg border p-3">
                <h4 className="text-xs font-medium text-muted-foreground">Selection</h4>
                {people ? (
                    <NameSetField label="Only these categories" names={peopleCategories(model).all} values={select.categories ?? []}
                                  onChange={(categories) => setSelect({categories})}/>
                ) : (
                    <div className="space-y-1">
                        <Label className="text-xs text-muted-foreground">Concept subtree</Label>
                        <Select value={select.subtree ?? WHOLE} onValueChange={(v) => setSelect({subtree: v === WHOLE ? undefined : v})}>
                            <SelectTrigger className="h-8 text-xs"><SelectValue/></SelectTrigger>
                            <SelectContent>
                                <SelectItem value={WHOLE}>The whole concept tree</SelectItem>
                                {groups.map((g) => (
                                    <SelectItem key={g.id} value={g.id}>{g.path ? TagPath.toDisplay(g.path) : groupName(g)}</SelectItem>
                                ))}
                            </SelectContent>
                        </Select>
                    </div>
                )}
                <div className="grid gap-2 sm:grid-cols-2">
                    <GroupSetField label="Only these groups" groups={groups} values={select.include ?? []}
                                   onChange={(include) => setSelect({include})}/>
                    <GroupSetField label="Leave out" groups={groups} values={select.exclude ?? []}
                                   onChange={(exclude) => setSelect({exclude})}/>
                </div>
                <p className="text-[11px] text-muted-foreground">
                    Hidden groups produce no tag unless listed in “Only these groups”.
                </p>
            </div>
        </div>
    )
}
