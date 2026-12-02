import {useState} from 'react'
import {Loader2, Plus} from 'lucide-react'
import {toast} from 'sonner'
import {Button} from '@/components/ui/button'
import {Input} from '@/components/ui/input'
import {Label} from '@/components/ui/label'
import {Select, SelectContent, SelectItem, SelectSeparator, SelectTrigger, SelectValue} from '@/components/ui/select'
import {useQueryClient} from '@tanstack/react-query'
import {useFacesEnabled, useGroupingMutations, useGroupingModels} from '@/hooks/useGrouping'
import {getPeopleModel} from '@/api/grouping'
import {apiErrorMessage} from '@/api/client'
import type {ModelKind} from '@/lib/types'

const NEW = '__new__:'
const PEOPLE = '__people__'
const CREATABLE: [Exclude<ModelKind, 'people'>, string][] = [['concepts', 'Kinds'], ['timeline', 'Trips']]

/** Pick the model a grouping tree projects, or create a concepts or timeline model (or the people
 *  model) on the spot (feature 40 §7). */
export function ModelPicker({value, onChange}: { value: string | null; onChange: (id: string) => void }) {
    const qc = useQueryClient()
    const {data} = useGroupingModels()
    const {createModel} = useGroupingMutations()
    const offerPeople = useFacesEnabled() && !!data && !data.models.some((m) => m.kind === 'people')
    const pickPeople = () =>
        getPeopleModel().then((m) => {
            void qc.invalidateQueries({queryKey: ['grouping']})
            onChange(m.id)
        }, (e) => toast.error(apiErrorMessage(e)))
    const [creating, setCreating] = useState<Exclude<ModelKind, 'people'> | null>(null)
    const [name, setName] = useState('')

    const create = () =>
        creating && createModel.mutate(
            {kind: creating, name: name.trim()},
            {
                onSuccess: (m) => {
                    setCreating(null)
                    setName('')
                    onChange(m.id)
                },
                onError: (e) => toast.error(apiErrorMessage(e)),
            },
        )

    return (
        <div className="space-y-1.5">
            <Label>Model</Label>
            {creating ? (
                <div className="flex gap-1.5">
                    <Input
                        autoFocus
                        value={name}
                        onChange={(e) => setName(e.target.value)}
                        onKeyDown={(e) => e.key === 'Enter' && name.trim() && create()}
                        placeholder={`New ${creating} model, e.g. ${CREATABLE.find(([k]) => k === creating)![1]}`}
                        className="h-8 text-sm"
                    />
                    <Button size="sm" className="h-8" onClick={create} disabled={!name.trim() || createModel.isPending}>
                        {createModel.isPending ? <Loader2 className="h-4 w-4 animate-spin"/> : 'Create'}
                    </Button>
                    <Button size="sm" variant="ghost" className="h-8" onClick={() => setCreating(null)}>Cancel</Button>
                </div>
            ) : (
                <Select value={value ?? undefined}
                        onValueChange={(v) => (v.startsWith(NEW)
                            ? setCreating(v.slice(NEW.length) as Exclude<ModelKind, 'people'>)
                            : v === PEOPLE ? void pickPeople() : onChange(v))}>
                    <SelectTrigger className="h-8 text-sm"><SelectValue placeholder="Choose a model"/></SelectTrigger>
                    <SelectContent>
                        {(data?.models ?? []).map((m) => (
                            <SelectItem key={m.id} value={m.id}>
                                {m.name || 'Unnamed model'} <span className="text-xs text-muted-foreground">· {m.kind}</span>
                            </SelectItem>
                        ))}
                        {!!data?.models.length && <SelectSeparator/>}
                        {offerPeople && <SelectItem value={PEOPLE}>People (faces)</SelectItem>}
                        {CREATABLE.map(([kind]) => (
                            <SelectItem key={kind} value={NEW + kind}>
                                <span className="flex items-center gap-1"><Plus className="h-3.5 w-3.5"/> New {kind} model…</span>
                            </SelectItem>
                        ))}
                    </SelectContent>
                </Select>
            )}
        </div>
    )
}
