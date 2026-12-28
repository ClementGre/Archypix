// One person's settings (feature 40 §7.1): category, linked identity and whether the name travels
// with shares (§14). One draft, one Save.

import {useState} from 'react'
import {Loader2, Save} from 'lucide-react'
import {toast} from 'sonner'
import {notify} from '@/stores/history'
import {useSaveShortcut} from '@/hooks/useShortcuts'
import {Button} from '@/components/ui/button'
import {Checkbox} from '@/components/ui/checkbox'
import {Label} from '@/components/ui/label'
import {Select, SelectContent, SelectItem, SelectTrigger, SelectValue} from '@/components/ui/select'
import {ContactInput} from '@/components/common/ContactInput'
import {useGroupingMutations} from '@/hooks/useGrouping'
import {apiErrorMessage} from '@/api/client'
import {GLOBAL_DOMAIN} from '@/lib/constants'
import {formatIdentity, parseIdentity} from '@/lib/identity'
import {categoryOf, peopleCategories} from '@/lib/models'
import type {GroupingModel, ModelGroup} from '@/lib/types'

export function PersonEditor({model, group}: { model: GroupingModel; group: ModelGroup }) {
    const {updateGroup} = useGroupingMutations()
    const {all, fallback} = peopleCategories(model)
    const server = {
        category: categoryOf(model, group),
        identity: group.data.identity ?? '',
        share_name: group.data.share_name ?? true,
    }
    const serverKey = JSON.stringify(server)
    const [draft, setDraft] = useState(server)
    const [synced, setSynced] = useState(serverKey)
    if (serverKey !== synced) {
        setDraft(server)
        setSynced(serverKey)
    }
    const [valid, setValid] = useState(true)
    const dirty = JSON.stringify(draft) !== serverKey
    const identity = draft.identity.replace(/^@$/, '').trim()
    const parsed = identity ? parseIdentity(identity, GLOBAL_DOMAIN) : null

    const save = () =>
        updateGroup.mutate(
            {
                modelId: group.model_id,
                groupId: group.id,
                body: {
                    category: draft.category === fallback ? null : draft.category,
                    identity: parsed ? formatIdentity(parsed) : null,
                    share_name: draft.share_name,
                },
            },
            {onSuccess: () => notify('Person saved'), onError: (e) => toast.error(apiErrorMessage(e))},
        )

    const canSave = dirty && valid && (!identity || !!parsed) && !updateGroup.isPending
    useSaveShortcut(save, canSave)

    return (
        <div className="space-y-3 rounded-lg border p-3 text-sm">
            <div className="flex flex-wrap items-center gap-2">
                <span className="text-xs text-muted-foreground">
                    {group.data.unnamed
                        ? 'Found automatically. Rename it to name this person.'
                        : `${group.data.prototypes ?? 0} reference face${group.data.prototypes === 1 ? '' : 's'} learned.`}
                </span>
                <div className="flex-1"/>
                <Button size="sm" className="h-7 gap-1.5" onClick={save}
                        disabled={!canSave}>
                    {updateGroup.isPending ? <Loader2 className="h-3.5 w-3.5 animate-spin"/> : <Save className="h-3.5 w-3.5"/>}
                    Save
                </Button>
            </div>
            <div className="grid gap-3 sm:grid-cols-2">
                <div className="space-y-1.5">
                    <Label className="text-xs text-muted-foreground">Category</Label>
                    <Select value={draft.category} onValueChange={(category) => setDraft({...draft, category})}>
                        <SelectTrigger className="h-8 text-xs"><SelectValue/></SelectTrigger>
                        <SelectContent>
                            {all.map((c) => <SelectItem key={c} value={c}>{c}{c === fallback ? ' (default)' : ''}</SelectItem>)}
                        </SelectContent>
                    </Select>
                </div>
                <div className="space-y-1.5">
                    <Label className="text-xs text-muted-foreground">Archypix account</Label>
                    <ContactInput value={draft.identity} onChange={(v) => setDraft({...draft, identity: v})}
                                  allowCustomValues={false} includeSelf defaultInstance={GLOBAL_DOMAIN}
                                  onValidityChange={setValid} placeholder="user:domain"/>
                </div>
            </div>
            <label className="flex items-start gap-2">
                <Checkbox checked={draft.share_name} onCheckedChange={(v) => setDraft({...draft, share_name: v === true})}
                          className="mt-0.5"/>
                <span>
                    Share the name
                    <span className="block text-xs text-muted-foreground">
                        People you share pictures with get it as a hint for their own faces. A linked account is
                        always hinted.
                    </span>
                </span>
            </label>
        </div>
    )
}
