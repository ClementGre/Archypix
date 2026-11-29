// One concept's scoring settings (feature 40 §7.2): prompts, threshold, exclusive children, and
// what the routine learned. One draft, one Save.

import {useState} from 'react'
import {AlertTriangle, Loader2, RotateCcw, Save, Sparkles, X} from 'lucide-react'
import {toast} from 'sonner'
import {Badge} from '@/components/ui/badge'
import {Button} from '@/components/ui/button'
import {Checkbox} from '@/components/ui/checkbox'
import {Input} from '@/components/ui/input'
import {Label} from '@/components/ui/label'
import {NumberInput} from '@/components/ui/number-input'
import {useGroupingMutations} from '@/hooks/useGrouping'
import {apiErrorMessage} from '@/api/client'
import {
    CONCEPT_DEFAULT_THRESHOLD,
    effectiveThreshold,
    PROBE_DEFAULT_THRESHOLD,
    staleThreshold,
} from '@/lib/models'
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
    const defaultCut = learned ? PROBE_DEFAULT_THRESHOLD : CONCEPT_DEFAULT_THRESHOLD

    const withPending = (d: Draft): Draft => {
        const p = prompt.trim()
        return p && !d.prompts.includes(p) ? {...d, prompts: [...d.prompts, p]} : d
    }
    const addPrompt = () => {
        setDraft(withPending(draft))
        setPrompt('')
    }
    // The prompt still being typed is saved too.
    const save = () =>
        updateGroup.mutate(
            {modelId: group.model_id, groupId: group.id, body: withPending(draft)},
            {
                onSuccess: () => {
                    setPrompt('')
                    toast.success('Concept saved')
                },
                // A new prompt is embedded on save: 503 while the text encoder is unavailable.
                onError: (e) => toast.error(apiErrorMessage(e)),
            },
        )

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
                <Label className="text-xs text-muted-foreground">Prompts (any language)</Label>
                <div className="flex flex-wrap items-center gap-1.5">
                    {draft.prompts.map((p) => (
                        <Badge key={p} variant="secondary" className="gap-1 pr-1 font-normal">
                            {p}
                            <button onClick={() => setDraft({...draft, prompts: draft.prompts.filter((x) => x !== p)})}
                                    className="rounded-full p-0.5 hover:bg-foreground/10" aria-label={`Remove ${p}`}>
                                <X className="h-2.5 w-2.5"/>
                            </button>
                        </Badge>
                    ))}
                    <Input
                        value={prompt}
                        onChange={(e) => setPrompt(e.target.value)}
                        onKeyDown={(e) => e.key === 'Enter' && addPrompt()}
                        onBlur={addPrompt}
                        maxLength={200}
                        placeholder="Add a prompt…"
                        className="h-7 w-44 text-xs"
                    />
                </div>
            </div>

            <div className="space-y-1.5">
                <Label className="text-xs text-muted-foreground">Threshold</Label>
                <div className="flex flex-wrap items-center gap-2">
                    <NumberInput
                        step="0.005"
                        min={0}
                        max={1}
                        value={draft.threshold ?? ''}
                        placeholder={String(defaultCut)}
                        onChange={(e) => setDraft({...draft, threshold: e.target.value === '' ? null : Number(e.target.value)})}
                        className="h-7 w-28 text-xs"
                    />
                    <span className="text-xs text-muted-foreground">
                        {draft.threshold == null ? `Default for the ${learned ? 'learned' : 'prompt'} scorer` : `Default ${defaultCut}`}
                    </span>
                    {draft.threshold != null && (
                        <Button variant="ghost" size="sm" className="h-7 gap-1 text-xs"
                                onClick={() => setDraft({...draft, threshold: null})}>
                            <RotateCcw className="h-3 w-3"/> Reset
                        </Button>
                    )}
                </div>
                {staleThreshold(group) && draft.threshold != null && (
                    <p className="flex items-start gap-1 text-[11px] text-amber-500">
                        <AlertTriangle className="mt-0.5 h-3 w-3 shrink-0"/>
                        This threshold ({effectiveThreshold(group)}) suits prompt scoring. Now that the concept has
                        learned, it lets almost everything in — reset it to use {PROBE_DEFAULT_THRESHOLD}.
                    </p>
                )}
            </div>

            {hasChildren && (
                <label className="flex items-start gap-2">
                    <Checkbox checked={draft.exclusive} onCheckedChange={(v) => setDraft({...draft, exclusive: v === true})}
                              className="mt-0.5"/>
                    <span>
                        Exclusive
                        <span className="block text-xs text-muted-foreground">
                            Its sub-concepts compete: a picture gets the best one only.
                        </span>
                    </span>
                </label>
            )}
        </div>
    )
}
