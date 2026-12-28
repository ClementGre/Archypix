import {useCallback, useState} from 'react'
import {TERMS} from '@/lib/terms'
import {AppLink} from '@/components/common/AppLink'
import {Advanced} from '@/components/common/Advanced'
import {AlertTriangle, ArrowLeft, Loader2, Save, Undo2} from 'lucide-react'
import axios from 'axios'
import {toast} from 'sonner'
import {notify} from '@/stores/history'
import {Badge} from '@/components/ui/badge'
import {Button} from '@/components/ui/button'
import {Input} from '@/components/ui/input'
import {Separator} from '@/components/ui/separator'
import {TagListField} from '@/components/tags/TagListField'
import {ServiceActions} from './ServiceActions'
import {PruneSettings} from './PruneSettings'
import {RuleEditor} from './RuleEditor'
import {SegmentEditor} from './SegmentEditor'
import {MappingEditor} from './MappingEditor'
import {GroupingEditor, PrimaryLocked} from './GroupingEditor'
import {SERVICE_TYPE_COLOR, SERVICE_TYPE_LABEL} from './serviceTypes'
import type {ConfigDraft} from './useReportDraft'
import {useTaggingMutations} from '@/hooks/useTaggingServices'
import {useRegisterUnsaved} from '@/stores/unsavedChanges'
import {apiErrorMessage} from '@/api/client'
import type {GroupingConfig, ServiceDetailResponse, ServicePatch} from '@/lib/types'

/** The service-level fields edited as one draft beside the type-specific config. */
type Settings = Required<Omit<ServicePatch, 'enabled' | 'promote_tags'>>

const settingsOf = (s: ServiceDetailResponse): Settings => ({
    name: s.name,
    requires: s.requires,
    excludes: s.excludes,
    prune_shadowed_manual_tags: s.prune_shadowed_manual_tags,
    keep_manual_tags: s.keep_manual_tags,
})

interface ServiceEditorProps {
    service: ServiceDetailResponse
    onDeleted: () => void
}

/**
 * Right-pane editor for the selected service. Every field is one draft with one Save / Reset in a
 * fixed header: service-level fields go through `PATCH`, the type config through `PUT …/config`.
 */
export function ServiceEditor({service, onDeleted}: ServiceEditorProps) {
    const {update, replaceConfig} = useTaggingMutations()
    const server = settingsOf(service)
    const serverKey = JSON.stringify(server)
    const [settings, setSettings] = useState(server)
    const [syncedKey, setSyncedKey] = useState(serverKey)
    if (serverKey !== syncedKey) {
        setSettings(server)
        setSyncedKey(serverKey)
    }
    const [configDraft, setConfigDraft] = useState<ConfigDraft | null>(null)
    const onDraft = useCallback((d: ConfigDraft) => setConfigDraft(d), [])
    // Remounting the type editor resets its draft.
    const [resetKey, setResetKey] = useState(0)

    const set = (patch: Partial<Settings>) => setSettings((s) => ({...s, ...patch}))
    const settingsDirty = JSON.stringify(settings) !== serverKey
    const dirty = settingsDirty || !!configDraft?.dirty
    const pending = update.isPending || replaceConfig.isPending
    // A primary grouping tree takes no gates (feature 40 §8); the server refuses them.
    const primaryTree = service.service_type === 'grouping'
        && !!((configDraft?.config ?? service.config) as GroupingConfig).primary
    const gated = settings.requires.length + settings.excludes.length > 0

    const save = async (): Promise<boolean> => {
        if (configDraft?.dirty && configDraft.error) {
            toast.error(configDraft.error)
            return false
        }
        const patch = async () => {
            if (!settingsDirty) return
            const changed = Object.fromEntries(
                Object.entries(settings).filter(([k, v]) => JSON.stringify(v) !== JSON.stringify(server[k as keyof Settings])),
            ) as ServicePatch
            if (changed.name !== undefined) changed.name = changed.name.trim()
            await update.mutateAsync({id: service.id, body: changed})
        }
        const put = async () => {
            if (configDraft?.dirty) await replaceConfig.mutateAsync({id: service.id, config: configDraft.config})
        }
        try {
            // A primary tree takes no gates: they go before it becomes primary, come back after it stops.
            if (primaryTree) {
                await patch()
                await put()
            } else {
                await put()
                await patch()
            }
            notify('Automation saved')
            return true
        } catch (err) {
            // A new `concept_score` prompt is embedded on save (feature 40 §11).
            const encoderDown = axios.isAxiosError(err) && err.response?.status === 503
            toast.error(encoderDown ? 'The text encoder is unavailable, so a new “Looks like” prompt cannot be embedded yet. Try again shortly.' : apiErrorMessage(err))
            return false
        }
    }
    const reset = () => {
        setSettings(server)
        setResetKey((k) => k + 1)
    }
    useRegisterUnsaved(`service:${service.id}`, dirty, save)

    const typeLabel = SERVICE_TYPE_LABEL[service.service_type]

    return (
        <div className="flex flex-col md:h-full">
            {/* md+: outside the scrolling body. Below md the document scrolls, so it pins under the top bar. */}
            <div className="sticky top-topbar z-[5] border-b bg-background/95 backdrop-blur md:static md:shrink-0">
                <div className="mx-auto flex max-w-3xl flex-wrap items-center gap-2 px-5 py-3">
                    <Button asChild variant="ghost" size="icon" className="-ml-2 h-8 w-8 text-muted-foreground lg:hidden">
                        <AppLink to="/tagging" aria-label="All automations"><ArrowLeft className="h-4 w-4"/></AppLink>
                    </Button>
                    <Badge variant="secondary" className={`border-0 font-medium ${SERVICE_TYPE_COLOR[service.service_type]}`}>
                        {typeLabel}
                    </Badge>
                    <Input
                        value={settings.name}
                        onChange={(e) => set({name: e.target.value})}
                        placeholder={`Unnamed ${typeLabel.toLowerCase()}`}
                        maxLength={255}
                        className="h-8 min-w-0 flex-1 basis-40 font-medium"
                        aria-label="Automation name"
                    />
                    <span className="text-sm text-muted-foreground">{service.enabled ? 'Enabled' : 'Disabled'}</span>
                    {dirty && (
                        <Button variant="ghost" size="sm" className="h-8 gap-1.5" onClick={reset} disabled={pending}>
                            <Undo2 className="h-4 w-4"/>
                            Reset
                        </Button>
                    )}
                    <Button size="sm" className="h-8 gap-1.5" onClick={() => void save()} disabled={!dirty || pending}>
                        {pending ? <Loader2 className="h-4 w-4 animate-spin"/> : <Save className="h-4 w-4"/>}
                        Save
                    </Button>
                    <ServiceActions service={service} onDeleted={onDeleted}/>
                </div>
            </div>

            <div className="md:min-h-0 md:flex-1 md:overflow-y-auto">
                <div className="mx-auto max-w-3xl space-y-5 p-5">
                    {service.last_error_msg && (
                        <p className="flex items-start gap-2 rounded-md border border-red-500/30 bg-red-500/5 px-3 py-2 text-xs text-red-500">
                            <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0"/>
                            <span>
                                The last run of this automation failed, so it kept its current tags: {service.last_error_msg}
                            </span>
                        </p>
                    )}
                    {/* Type-specific config */}
                    <section key={resetKey}>
                        {service.service_type === 'rule' && <RuleEditor rules={service.rules} onDraft={onDraft}/>}
                        {service.service_type === 'segmentation' && <SegmentEditor service={service} onDraft={onDraft}/>}
                        {service.service_type === 'shared_tag_mapping' && <MappingEditor service={service} onDraft={onDraft}/>}
                        {service.service_type === 'grouping' && <GroupingEditor service={service} onDraft={onDraft}/>}
                    </section>

                    <Separator/>

                    <Advanced label={`${TERMS.appliesTo}, manual tags`} className="space-y-5">
                    <section>
                        <h3 className="mb-2 text-xs font-medium uppercase tracking-wide text-muted-foreground">{TERMS.appliesTo}</h3>
                        <div className="space-y-2 rounded-lg border p-3 text-sm">
                            <PrimaryLocked locked={primaryTree && !gated}>
                                {primaryTree && gated && (
                                    <p className="text-[11px] text-destructive">A main view takes no conditions: remove them, or move them to the smart group's scope.</p>
                                )}
                                <TagListField
                                    label={TERMS.onlyWhenTagged}
                                    values={settings.requires}
                                    onChange={(requires) => set({requires})}
                                    excludePaths={settings.excludes}
                                    color="emerald"
                                    allowCreate={false}
                                    emptyHint="None"
                                />
                                <TagListField
                                    label={TERMS.notWhenTagged}
                                    values={settings.excludes}
                                    onChange={(excludes) => set({excludes})}
                                    excludePaths={settings.requires}
                                    color="red"
                                    allowCreate={false}
                                    emptyHint="None"
                                />
                            </PrimaryLocked>
                        </div>
                    </section>

                    {/* Manual tag pruning — never offered for grouping trees (feature 40 §3 inv. 3) */}
                    {service.service_type !== 'grouping' && <section>
                        <h3 className="mb-2 text-xs font-medium uppercase tracking-wide text-muted-foreground">Manual tags</h3>
                        <div className="rounded-lg border p-3">
                            <PruneSettings
                                prune={settings.prune_shadowed_manual_tags}
                                keep={settings.keep_manual_tags}
                                onChange={set}
                            />
                        </div>
                    </section>}
                    </Advanced>
                </div>
            </div>
        </div>
    )
}
