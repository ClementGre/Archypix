// A grouping model's page (feature 40 §16): settings and scope gates, its trees, the group board,
// and the selected group's concept / person editor or timeline facts over its members grid.

import {useEffect, useState} from 'react'
import {Advanced} from '@/components/common/Advanced'
import {TERMS} from '@/lib/terms'
import {Link, Navigate, useLocation, useNavigate, useParams, useSearchParams} from 'react-router-dom'
import {ArrowLeft, ArrowUpRight, Loader2, Plus, Save, Trash2} from 'lucide-react'
import {toast} from 'sonner'
import {Badge} from '@/components/ui/badge'
import {Button} from '@/components/ui/button'
import {Checkbox} from '@/components/ui/checkbox'
import {Input} from '@/components/ui/input'
import {Skeleton} from '@/components/ui/skeleton'
import {
    AlertDialog,
    AlertDialogCancel,
    AlertDialogContent,
    AlertDialogDescription,
    AlertDialogFooter,
    AlertDialogHeader,
    AlertDialogTitle,
    AlertDialogTrigger,
} from '@/components/ui/alert-dialog'
import {TagListField} from '@/components/tags/TagListField'
import {SidePanel} from '@/components/layout/SidePanel'
import {SelectionPanel} from '@/components/photos/SelectionPanel'
import {GroupedGridProvider} from '@/components/photos/grouped/GroupedGridContext'
import {FlatStream, GridLightbox} from '@/components/photos/grouped/FlatStream'
import {useGridVariant} from '@/components/photos/grouped/PhotoCards'
import {SERVICE_TYPE_COLOR} from '@/components/tagging/serviceTypes'
import {NewGroupingDialog} from '@/components/tagging/NewGroupingDialog'
import {type BoardPick, GroupBoard} from '@/components/grouping/GroupBoard'
import {ConceptEditor} from '@/components/grouping/ConceptEditor'
import {PersonEditor} from '@/components/grouping/PersonEditor'
import {TimelineGroupInfo} from '@/components/grouping/TimelineGroupInfo'
import {TimelineSettingsFields} from '@/components/grouping/TimelineSettingsFields'
import {SettingInfo, SettingLabel} from '@/components/grouping/SettingLabel'
import {ChipListInput} from '@/components/common/ChipListInput'
import {useGroupingModel, useGroupingModels, useGroupingMutations, useModelGroups, useModelPictures} from '@/hooks/useGrouping'
import {useTaggingServices} from '@/hooks/useTaggingServices'
import {useIsMobile} from '@/hooks/useMediaQuery'
import {hasSelection, useSelectionStore} from '@/stores/selection'
import {useUIStore} from '@/stores/ui'
import {apiErrorMessage} from '@/api/client'
import type {ModelPictureState} from '@/api/grouping'
import {groupName, kindCopy, type ModelList} from '@/lib/models'
import {cn, TagPath, withPendingChip} from '@/lib/utils'
import type {GroupingModel, GroupingServiceDetail, ModelGroup, PeopleSettings, TimelineSettings} from '@/lib/types'

/** The people model's settings (§7.1); categories are tag labels. */
function PeopleSettingsFields({settings, onChange, pending, onPending}: {
    settings: PeopleSettings
    onChange: (s: PeopleSettings) => void
    pending: string
    onPending: (text: string) => void
}) {
    return (
        <div className="space-y-3 rounded-lg border p-3 text-sm">
            <div className="space-y-1.5">
                <SettingLabel help="categories">Categories</SettingLabel>
                <ChipListInput values={settings.categories ?? []} onChange={(categories) => onChange({...settings, categories})}
                               pending={pending} onPending={onPending} normalize={TagPath.slugify}
                               placeholder="e.g. Family"/>
                <div className="flex items-center gap-2">
                    <span className="flex items-center gap-0.5 text-xs text-muted-foreground">People without one go to <SettingInfo help="default_category"/></span>
                    <Input value={settings.default_category ?? 'Others'} className="h-7 w-32 font-mono text-xs"
                           onChange={(e) => onChange({...settings, default_category: e.target.value})}
                           onBlur={(e) => onChange({...settings, default_category: TagPath.slugify(e.target.value) || 'Others'})}/>
                </div>
            </div>
            <label className="flex items-start gap-2">
                <Checkbox checked={(settings.after_removal ?? 'reassign') === 'hold'} className="mt-0.5"
                          onCheckedChange={(v) => onChange({...settings, after_removal: v === true ? 'hold' : 'reassign'})}/>
                <span>
                    Hold a face once its person is removed <SettingInfo help="after_removal"/>
                    <span className="block text-xs text-muted-foreground">
                        Otherwise the face is offered to the next most likely person.
                    </span>
                </span>
            </label>
        </div>
    )
}

function ModelSettings({model, groups}: { model: GroupingModel; groups: ModelGroup[] }) {
    const {updateModel} = useGroupingMutations()
    const people = model.kind === 'people'
    // Concepts models have no settings keys.
    const server = {
        name: model.name,
        requires: model.requires,
        excludes: model.excludes,
        ...(model.kind !== 'concepts' ? {settings: model.settings} : {}),
    }
    const serverKey = JSON.stringify(server)
    const [draft, setDraft] = useState(server)
    const [synced, setSynced] = useState(serverKey)
    if (serverKey !== synced) {
        setDraft(server)
        setSynced(serverKey)
    }
    const [category, setCategory] = useState('')
    const peopleDraft = draft.settings as PeopleSettings
    const dirty = JSON.stringify(draft) !== serverKey || !!category.trim()
    // The category still being typed is saved too.
    const save = () =>
        updateModel.mutate(
            {
                id: model.id,
                body: {
                    ...draft,
                    name: draft.name.trim(),
                    ...(people
                        ? {settings: {...peopleDraft, categories: withPendingChip(peopleDraft.categories ?? [], category, TagPath.slugify)}}
                        : {}),
                },
            },
            {
                onSuccess: () => {
                    setCategory('')
                    toast.success('Smart group saved')
                },
                onError: (e) => toast.error(apiErrorMessage(e)),
            },
        )

    return (
        <section className="space-y-2">
            <div className="flex items-center gap-2">
                <Input value={draft.name} onChange={(e) => setDraft({...draft, name: e.target.value})}
                       placeholder={TERMS.unnamedSmartGroup} className="h-8 min-w-0 flex-1 font-medium" aria-label="Smart group name"/>
                <Button size="sm" className="h-8 gap-1.5" onClick={save} disabled={!dirty || updateModel.isPending}>
                    {updateModel.isPending ? <Loader2 className="h-4 w-4 animate-spin"/> : <Save className="h-4 w-4"/>}
                    Save
                </Button>
                <DeleteModel model={model}/>
            </div>
            {people && (
                <PeopleSettingsFields settings={peopleDraft} onChange={(settings) => setDraft({...draft, settings: {...settings}})}
                                      pending={category} onPending={setCategory}/>
            )}
            <Advanced label="Scope and tuning" className="space-y-2">
            <div className="space-y-2 rounded-lg border p-3 text-sm">
                <p className="text-xs text-muted-foreground">Scope: what the smart group learns from and may tag at all.</p>
                <TagListField label={<>{TERMS.onlyWhenTagged} <SettingInfo help="requires"/></>} values={draft.requires} onChange={(requires) => setDraft({...draft, requires})}
                              excludePaths={draft.excludes} color="emerald" allowCreate={false} emptyHint="None"/>
                <TagListField label={<>{TERMS.notWhenTagged} <SettingInfo help="excludes"/></>} values={draft.excludes} onChange={(excludes) => setDraft({...draft, excludes})}
                              excludePaths={draft.requires} color="red" allowCreate={false} emptyHint="None"/>
            </div>
            {model.kind === 'timeline' && (
                <TimelineSettingsFields settings={draft.settings as TimelineSettings} groups={groups}
                                        onChange={(settings) => setDraft({...draft, settings: {...settings}})}/>
            )}
            </Advanced>
        </section>
    )
}

function DeleteModel({model}: { model: GroupingModel }) {
    const navigate = useNavigate()
    const {deleteModel} = useGroupingMutations()
    const [promote, setPromote] = useState(true)
    return (
        <AlertDialog>
            <AlertDialogTrigger asChild>
                <Button variant="ghost" size="icon" className="h-8 w-8 text-muted-foreground hover:text-destructive" aria-label="Delete smart group">
                    <Trash2 className="h-4 w-4"/>
                </Button>
            </AlertDialogTrigger>
            <AlertDialogContent>
                <AlertDialogHeader>
                    <AlertDialogTitle>Delete {model.name || 'this smart group'}?</AlertDialogTitle>
                    <AlertDialogDescription>
                        Its views are deleted with it, then its groups and everything it learned. There is no undo.
                    </AlertDialogDescription>
                </AlertDialogHeader>
                <label className="flex items-start gap-2 text-sm">
                    <Checkbox checked={promote} onCheckedChange={(v) => setPromote(v === true)} className="mt-0.5"/>
                    <span>
                        Promote its tags to manual
                        <span className="block text-xs text-muted-foreground">Keep them as your own tags instead.</span>
                    </span>
                </label>
                <AlertDialogFooter>
                    <AlertDialogCancel>Cancel</AlertDialogCancel>
                    <Button variant="destructive" disabled={deleteModel.isPending} onClick={() =>
                        deleteModel.mutate({id: model.id, promoteTags: promote}, {
                            onSuccess: () => navigate('/models'),
                            onError: (e) => toast.error(apiErrorMessage(e)),
                        })
                    }>
                        Delete
                    </Button>
                </AlertDialogFooter>
            </AlertDialogContent>
        </AlertDialog>
    )
}

function ModelTrees({modelId, trees}: { modelId: string; trees: GroupingServiceDetail[] }) {
    const navigate = useNavigate()
    const [open, setOpen] = useState(false)
    return (
        <section className="space-y-1">
            <div className="flex items-center justify-between">
                <h3 className="text-xs font-medium uppercase tracking-wide text-muted-foreground">Views</h3>
                <Button variant="ghost" size="sm" className="h-7 gap-1 text-xs" onClick={() => setOpen(true)}>
                    <Plus className="h-3.5 w-3.5"/> New view
                </Button>
            </div>
            {trees.length === 0 && (
                <p className="text-xs text-muted-foreground">
                    No view yet: the smart group learns, but tags nothing. A main view makes your tags its decisions.
                </p>
            )}
            {trees.map((t) => (
                <Link key={t.id} to={`/tagging/${t.id}`}
                      className="flex items-center gap-2 rounded-md px-1 py-1 text-sm hover:bg-muted/60">
                    <span className="min-w-0 flex-1 truncate font-mono text-xs">{TagPath.toDisplay(t.config.root)}</span>
                    {t.config.primary && (
                        <Badge variant="secondary" className={`border-0 text-[10px] ${SERVICE_TYPE_COLOR.grouping}`}>{TERMS.mainView.toLowerCase()}</Badge>
                    )}
                    {!t.enabled && <span className="text-[11px] text-muted-foreground">disabled</span>}
                    <ArrowUpRight className="h-3.5 w-3.5 shrink-0 text-muted-foreground"/>
                </Link>
            ))}
            <NewGroupingDialog open={open} onOpenChange={setOpen} modelId={modelId} onCreated={(id) => navigate(`/tagging/${id}`)}/>
        </section>
    )
}

function MembersGrid({model, pick}: { model: GroupingModel; pick: BoardPick }) {
    const variant = useGridVariant()
    const group = typeof pick === 'object' && pick ? pick.group : null
    const state: ModelPictureState = typeof pick === 'string' ? pick : pick?.faceUnknown ? 'face_unknown' : 'members'
    const q = useModelPictures(model.id, group, state, variant)
    const clear = useSelectionStore((s) => s.clear)
    useEffect(() => clear(), [clear, model.id, group, state])
    const empty = kindCopy(model.kind).lists.find(([l]) => l === state)?.[2]
    return (
        <GroupedGridProvider>
            <div className="p-grid" onMouseDown={(e) => e.target === e.currentTarget && clear()}>
                <FlatStream sectionKey={`model:${model.id}:${group ?? ''}:${state}`} query={q}
                            empty={group ? 'No pictures here yet.' : empty ?? 'No pictures here yet.'}/>
            </div>
            <GridLightbox/>
        </GroupedGridProvider>
    )
}

const LISTS = new Set<string>(['unmatched', 'face_unknown', 'pool'])

/** `/models/:id` (feature 40 §16). */
export default function ModelPage() {
    const {id = ''} = useParams<{ id: string }>()
    const [sp, setSp] = useSearchParams()
    const {data: model, isLoading, error} = useGroupingModel(id)
    const {data: groups = []} = useModelGroups(id)
    const {data: services} = useTaggingServices()
    const trees = (services ?? []).filter(
        (s): s is GroupingServiceDetail => s.service_type === 'grouping' && s.config.model_id === id,
    )

    const state = sp.get('state')
    const pick: BoardPick = sp.get('group')
        ? {group: sp.get('group')!, faceUnknown: state === 'face_unknown'}
        : state && LISTS.has(state) ? (state as ModelList) : null
    const setPick = (p: BoardPick) =>
        setSp(() => {
            const next = new URLSearchParams()
            if (typeof p === 'string') next.set('state', p)
            else if (p) {
                next.set('group', p.group)
                if (p.faceUnknown) next.set('state', 'face_unknown')
            }
            return next
        })
    const picked = typeof pick === 'object' && pick ? groups.find((g) => g.id === pick.group) ?? null : null

    const isMobile = useIsMobile()
    const {rightSidebarWidth, setRightWidth, mobileDrawer, closeMobileDrawer} = useUIStore()
    const selected = useSelectionStore(hasSelection)
    const clear = useSelectionStore((s) => s.clear)

    if (isLoading) return <div className="space-y-2 p-5"><Skeleton className="h-8 w-64"/><Skeleton className="h-40 w-full"/></div>
    if (error || !model) {
        return <p className="p-5 text-sm text-destructive">{error ? apiErrorMessage(error) : 'Smart group not found.'}</p>
    }
    const people = model.kind === 'people'
    const listLabel = kindCopy(model.kind).lists.find(([l]) => l === pick)?.[1]

    return (
        <div className="flex md:h-full">
            <div className={`${pick ? 'hidden lg:block' : 'block'} w-full shrink-0 space-y-5 border-r bg-sidebar p-4 md:overflow-y-auto lg:w-96`}>
                <Link to="/models" className="flex items-center gap-1 text-xs text-muted-foreground hover:text-foreground">
                    <ArrowLeft className="h-3.5 w-3.5"/> {TERMS.smartGroups}
                </Link>
                <ModelSettings model={model} groups={groups}/>
                <ModelTrees modelId={model.id} trees={trees}/>
                <GroupBoard model={model} groups={groups} pick={pick} onPick={setPick}/>
            </div>

            <div className={`${pick ? 'flex' : 'hidden lg:flex'} min-w-0 flex-1 flex-col md:overflow-y-auto`}>
                <div className="space-y-3 border-b p-4">
                    <div className="flex flex-wrap items-center gap-2">
                        <Button variant="ghost" size="icon" onClick={() => setPick(null)} aria-label="Back to the board"
                                className="-ml-2 h-8 w-8 text-muted-foreground lg:hidden">
                            <ArrowLeft className="h-4 w-4"/>
                        </Button>
                        <h2 className="min-w-0 flex-1 truncate text-base font-semibold">
                            {picked ? groupName(picked) : listLabel ?? 'All members'}
                        </h2>
                        {picked && people && (
                            <div className="flex rounded-md border p-0.5 text-xs">
                                {([false, true] as const).map((fu) => (
                                    <button key={String(fu)} onClick={() => setPick({group: picked.id, faceUnknown: fu})}
                                            className={cn('rounded px-2 py-0.5', (typeof pick === 'object' && !!pick?.faceUnknown) === fu
                                                ? 'bg-primary/10 text-foreground' : 'text-muted-foreground hover:text-foreground')}>
                                        {fu ? 'Face unknown' : `${picked.member_count} members`}
                                    </button>
                                ))}
                            </div>
                        )}
                        {picked && !people && <span className="text-xs tabular-nums text-muted-foreground">{picked.member_count} members</span>}
                        {picked?.path && (
                            <Button asChild variant="ghost" size="sm" className="h-7 gap-1 text-xs">
                                <Link to={`/?tag=${encodeURIComponent(picked.path)}`}>Open tag <ArrowUpRight className="h-3.5 w-3.5"/></Link>
                            </Button>
                        )}
                    </div>
                    {picked && model.kind === 'concepts' && (
                        <ConceptEditor key={picked.id} group={picked} hasChildren={groups.some((g) => g.parent_id === picked.id)}/>
                    )}
                    {picked && people && <PersonEditor key={picked.id} model={model} group={picked}/>}
                    {picked && model.kind === 'timeline' && (
                        <TimelineGroupInfo group={picked} parent={groups.find((g) => g.id === picked.parent_id) ?? null}/>
                    )}
                </div>
                <MembersGrid model={model} pick={pick}/>
            </div>

            <SidePanel
                side="right"
                width={rightSidebarWidth}
                onResize={setRightWidth}
                open={isMobile ? mobileDrawer === 'right' : selected}
                onClose={isMobile ? closeMobileDrawer : clear}
            >
                <SelectionPanel/>
            </SidePanel>
        </div>
    )
}

/** Old `/people` links: the people model's page, else the model list. */
export function PeopleRedirect() {
    const {search} = useLocation()
    const {data, error} = useGroupingModels()
    if (!data && !error) return null
    const people = data?.models.find((m) => m.kind === 'people')
    return <Navigate to={people ? `/models/${people.id}${search}` : '/models'} replace/>
}
