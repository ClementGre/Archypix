import {useState} from 'react'
import {useQueryClient} from '@tanstack/react-query'
import {Loader2} from 'lucide-react'
import {toast} from 'sonner'
import {Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle} from '@/components/ui/dialog'
import {Button} from '@/components/ui/button'
import {Checkbox} from '@/components/ui/checkbox'
import {Input} from '@/components/ui/input'
import {Label} from '@/components/ui/label'
import {TagPathField} from '@/components/tags/TagMetaFields'
import {useFacesEnabled, useGroupingModels} from '@/hooks/useGrouping'
import {useTaggingServices} from '@/hooks/useTaggingServices'
import {createGroup, createModel, getPeopleModel, updateModel} from '@/api/grouping'
import {createService} from '@/api/tagging'
import {apiErrorMessage} from '@/api/client'
import {invalidatePicturesAndTags} from '@/lib/invalidation'
import {rootToWire} from '@/lib/models'
import {cn, TagPath} from '@/lib/utils'
import type {GroupingConfig} from '@/lib/types'

/** `screenshot` → `Screenshot`: the starter label is the prompt, its capitalised slug the tag. */
const starterSlug = (label: string) => TagPath.slugify(label.charAt(0).toUpperCase() + label.slice(1))

type Creatable = 'concepts' | 'timeline' | 'people'

/** Per kind: default name (and root), description, and the primary tree's extra options. */
const KINDS: Record<Creatable, { label: string; name: string; about: string; tree: Partial<GroupingConfig> }> = {
    concepts: {
        label: 'Concepts',
        name: 'Kinds',
        about: 'Concepts sort pictures by what they show. Each starts from its text prompts and learns from the pictures you tag under its main view.',
        tree: {},
    },
    timeline: {
        label: 'Timeline',
        name: 'Trips',
        about: 'A timeline finds the places you keep coming back to (zones), and trips and other events away from them, from capture dates and GPS. The main view nests events by year (Trips / 2024 / Rome trip), each named after its place and month until you rename it.',
        tree: {layout: ['year']},
    },
    people: {
        label: 'People',
        name: 'People',
        about: 'People finds the faces in your pictures and groups them by person. Name a face in the viewer (F) to teach it; there is one people model.',
        tree: {},
    },
}

/** The people model is get-or-create (§7): created under its default name, then renamed. */
async function peopleModel(name: string): Promise<string> {
    const model = await getPeopleModel()
    if (name && name !== model.name) await updateModel(model.id, {name})
    return model.id
}

/** A concepts model with its starter concepts (§7.2), a timeline model, or the people model (once,
 *  faces on), and optionally its primary tree in one go. */
export function NewModelDialog({open, onOpenChange, onCreated}: {
    open: boolean
    onOpenChange: (open: boolean) => void
    onCreated: (modelId: string) => void
}) {
    const qc = useQueryClient()
    const {data} = useGroupingModels()
    const {data: services} = useTaggingServices()
    const faces = useFacesEnabled()
    const kinds = (Object.keys(KINDS) as Creatable[])
        .filter((k) => k !== 'people' || (faces && !data?.models.some((m) => m.kind === 'people')))
    const [kind, setKind] = useState<Creatable>('concepts')
    const starters = kind === 'concepts' ? data?.starter_concepts ?? [] : []
    const [name, setName] = useState('Kinds')
    const [root, setRoot] = useState('/Kinds')
    const [picked, setPicked] = useState<string[] | null>(null)
    const pickKind = (k: Creatable) => {
        setKind(k)
        setName(KINDS[k].name)
        setRoot(`/${KINDS[k].name}`)
    }
    const [pending, setPending] = useState(false)
    const chosen = starters.length ? picked ?? starters : []
    const wire = rootToWire(root)
    // Grouping roots never overlap (§3 inv. 6): checked up front, so the model is not created for nothing.
    const overlap = !!wire && (services ?? []).some((s) => {
        if (s.service_type !== 'grouping') return false
        const r = s.config.root
        return r === wire || r.startsWith(`${wire}.`) || wire.startsWith(`${r}.`)
    })

    const close = (o: boolean) => {
        onOpenChange(o)
        if (o) return
        pickKind('concepts')
        setPicked(null)
    }

    const submit = async () => {
        setPending(true)
        let modelId: string | null = null
        try {
            modelId = kind === 'people' ? await peopleModel(name.trim()) : (await createModel({kind, name: name.trim()})).id
            for (const label of chosen) await createGroup(modelId, {slug: starterSlug(label), prompts: [label]})
            if (wire) {
                const config = {...KINDS[kind].tree, model_id: modelId, root: wire, primary: true}
                await createService({service_type: 'grouping', config})
            }
        } catch (err) {
            toast.error(modelId ? 'The model was created, but setting it up failed' : 'Could not create the model', {
                description: apiErrorMessage(err),
            })
        } finally {
            setPending(false)
            void qc.invalidateQueries({queryKey: ['tagging']})
            invalidatePicturesAndTags(qc)
        }
        // Once the model exists, finish on its page rather than offering to create it again.
        if (modelId) {
            close(false)
            onCreated(modelId)
        }
    }

    return (
        <Dialog open={open} onOpenChange={close}>
            <DialogContent>
                <DialogHeader>
                    <DialogTitle>New smart group</DialogTitle>
                    <DialogDescription>{KINDS[kind].about}</DialogDescription>
                </DialogHeader>
                <div className="space-y-3">
                    <div className="flex rounded-md border p-0.5 text-sm">
                        {kinds.map((k) => (
                            <button key={k} onClick={() => pickKind(k)}
                                    className={cn('flex-1 rounded px-2 py-1', kind === k
                                        ? 'bg-primary/10 text-foreground' : 'text-muted-foreground hover:text-foreground')}>
                                {KINDS[k].label}
                            </button>
                        ))}
                    </div>
                    <div className="space-y-1.5">
                        <Label htmlFor="model-name">Name</Label>
                        <Input id="model-name" value={name} onChange={(e) => setName(e.target.value)} className="h-8"/>
                    </div>
                    <TagPathField label="Main view root (empty for none)" value={root} onChange={setRoot}>
                        {overlap && <p className="text-[11px] text-destructive">Another grouping tree already uses this root or overlaps it.</p>}
                    </TagPathField>
                    {starters.length > 0 && (
                        <div className="space-y-1.5">
                            <Label>Starter concepts</Label>
                            <div className="flex flex-wrap gap-x-4 gap-y-1.5">
                                {starters.map((s) => (
                                    <label key={s} className="flex items-center gap-1.5 text-sm">
                                        <Checkbox
                                            checked={chosen.includes(s)}
                                            onCheckedChange={(v) => setPicked(v === true ? [...chosen, s] : chosen.filter((c) => c !== s))}
                                        />
                                        {s}
                                    </label>
                                ))}
                            </div>
                        </div>
                    )}
                </div>
                <DialogFooter>
                    <Button variant="ghost" onClick={() => close(false)}>Cancel</Button>
                    <Button onClick={() => void submit()} disabled={pending || overlap}>
                        {pending && <Loader2 className="mr-1.5 h-4 w-4 animate-spin"/>}
                        Create
                    </Button>
                </DialogFooter>
            </DialogContent>
        </Dialog>
    )
}
