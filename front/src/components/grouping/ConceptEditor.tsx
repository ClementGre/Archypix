// One concept's scoring settings (feature 40 §7.2): prompts, threshold, exclusive children, and
// what the routine learned. One draft, one Save.

import {useState} from 'react'
import {AlertTriangle, Loader2, RotateCcw, Save, Sparkles} from 'lucide-react'
import {toast} from 'sonner'
import {notify} from '@/stores/history'
import {useSaveShortcut} from '@/hooks/useShortcuts'
import {Badge} from '@/components/ui/badge'
import {Button} from '@/components/ui/button'
import {Checkbox} from '@/components/ui/checkbox'
import {SettingInfo, SettingLabel} from '@/components/grouping/SettingLabel'
import {ChipListInput} from '@/components/common/ChipListInput'
import {ScoreInput} from '@/components/common/ScoreInput'
import {useConceptDefaults, useGroupingMutations} from '@/hooks/useGrouping'
import {apiErrorMessage} from '@/api/client'
import {conceptScale, effectiveThreshold, formatScore, staleThreshold} from '@/lib/models'
import {withPendingChip} from '@/lib/utils'
import type {ModelGroup} from '@/lib/types'

interface Draft {
    prompts: string[]
    threshold: number | null
    exclusive: boolean
}

const draftOf = (g: ModelGroup): Draft => ({
    prompts: g.data.prompts ?? [],
    threshold: g.data.threshold ?? null,
    exclusive: g.data.exclusive ?? false,
})

export function ConceptEditor({group, hasChildren}: { group: ModelGroup; hasChildren: boolean }) {
    const {updateGroup} = useGroupingMutations()
    const server = draftOf(group)
    const serverKey = JSON.stringify(server)
    const [draft, setDraft] = useState(server)
    const [synced, setSynced] = useState(serverKey)
    if (serverKey !== synced) {
        setDraft(server)
        setSynced(serverKey)
    }
    const [prompt, setPrompt] = useState('')
    const dirty = JSON.stringify(draft) !== serverKey || !!prompt.trim()
    const learned = group.data.learned
    const defaults = useConceptDefaults()
    // A draft keeps the scale it was started on: the probe may train while it is edited.
    const liveScale = conceptScale(group)
    const [scale, setScale] = useState(liveScale)
    if (!dirty && scale !== liveScale) setScale(liveScale)
    const defaultCut = scale === 'linear' ? defaults.probe : defaults.concept

    const withPending = (d: Draft): Draft => ({...d, prompts: withPendingChip(d.prompts, prompt)})
    // The prompt still being typed is saved too.
    const save = () =>
        updateGroup.mutate(
            {modelId: group.model_id, groupId: group.id, body: withPending(draft)},
            {
                onSuccess: () => {
                    setPrompt('')
                    notify('Concept saved')
                },
                // A new prompt is embedded on save: 503 while the text encoder is unavailable.
                onError: (e) => toast.error(apiErrorMessage(e)),
            },
        )

    useSaveShortcut(save, dirty && !updateGroup.isPending)

    return (
        <div className="space-y-3 rounded-lg border p-3 text-sm">
            <div className="flex flex-wrap items-center gap-2">
                {learned ? (
                    <Badge variant="secondary" className="gap-1 border-0 bg-primary/15 text-primary">
                        <Sparkles className="h-3 w-3"/>
                        Learned · {learned.positives} examples, {learned.negatives} counter-examples
                    </Badge>
                ) : (
                    <span className="text-xs text-muted-foreground">
                        {draft.prompts.length
                            ? 'Scored from its prompts until it has 3 tagged examples, then learned from them.'
                            : 'No prompt: only your tags place pictures here until it has 3 examples.'}
                    </span>
                )}
                <div className="flex-1"/>
                <Button size="sm" className="h-7 gap-1.5" onClick={save} disabled={!dirty || updateGroup.isPending}>
                    {updateGroup.isPending ? <Loader2 className="h-3.5 w-3.5 animate-spin"/> : <Save className="h-3.5 w-3.5"/>}
                    Save
                </Button>
            </div>

            <div className="space-y-1.5">
                <SettingLabel help="prompts">Prompts (any language)</SettingLabel>
                <ChipListInput values={draft.prompts} onChange={(prompts) => setDraft({...draft, prompts})}
                               pending={prompt} onPending={setPrompt} maxLength={200} placeholder="Add a prompt…"/>
            </div>

            <div className="space-y-1.5">
                <SettingLabel help="threshold">Threshold</SettingLabel>
                <div className="flex flex-wrap items-center gap-2">
                    <ScoreInput value={draft.threshold} scale={scale} placeholder={defaultCut} className="w-28"
                                onChange={(threshold) => setDraft({...draft, threshold})}/>
                    <span className="text-xs text-muted-foreground">
                        {draft.threshold == null
                            ? `Default for the ${scale === 'linear' ? 'learned' : 'prompt'} scorer`
                            : `Default ${formatScore(defaultCut, scale)}`}
                    </span>
                    {draft.threshold != null && (
                        <Button variant="ghost" size="sm" className="h-7 gap-1 text-xs"
                                onClick={() => setDraft({...draft, threshold: null})}>
                            <RotateCcw className="h-3 w-3"/> Reset
                        </Button>
                    )}
                </div>
                {scale !== liveScale && (
                    <p className="flex items-start gap-1 text-[11px] text-amber-500">
                        <AlertTriangle className="mt-0.5 h-3 w-3 shrink-0"/>
                        The concept {learned ? 'learned' : 'went back to its prompts'} while you edited: this threshold is
                        on the {scale === 'linear' ? 'learned' : 'prompt'} scale, but will apply to the {learned ? 'learned' : 'prompt'} scorer.
                    </p>
                )}
                {scale === liveScale && staleThreshold(group, defaults) && draft.threshold != null && (
                    <p className="flex items-start gap-1 text-[11px] text-amber-500">
                        <AlertTriangle className="mt-0.5 h-3 w-3 shrink-0"/>
                        This threshold ({formatScore(effectiveThreshold(group, defaults), scale)}) suits prompt scoring. Now
                        that the concept has learned, it lets almost everything in — reset it to use {formatScore(defaults.probe, scale)}.
                    </p>
                )}
            </div>

            {hasChildren && (
                <label className="flex items-start gap-2">
                    <Checkbox checked={draft.exclusive} onCheckedChange={(v) => setDraft({...draft, exclusive: v === true})}
                              className="mt-0.5"/>
                    <span>
                        Exclusive <SettingInfo help="exclusive"/>
                        <span className="block text-xs text-muted-foreground">
                            Its sub-concepts compete: a picture gets the best one only.
                        </span>
                    </span>
                </label>
            )}
        </div>
    )
}
