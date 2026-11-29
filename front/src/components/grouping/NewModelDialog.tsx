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
import {useGroupingModels} from '@/hooks/useGrouping'
import {createGroup, createModel} from '@/api/grouping'
import {createService} from '@/api/tagging'
import {apiErrorMessage} from '@/api/client'
import {invalidatePicturesAndTags} from '@/lib/invalidation'
import {rootToWire} from '@/lib/models'
import {TagPath} from '@/lib/utils'

/** `screenshot` → `Screenshot`: the starter label is the prompt, its capitalised slug the tag. */
const starterSlug = (label: string) => TagPath.slugify(label.charAt(0).toUpperCase() + label.slice(1))

/** A concepts model, its starter concepts (§7.2) and, optionally, its primary tree in one go. */
export function NewModelDialog({open, onOpenChange, onCreated}: {
    open: boolean
    onOpenChange: (open: boolean) => void
    onCreated: (modelId: string) => void
}) {
    const qc = useQueryClient()
    const {data} = useGroupingModels()
    const starters = data?.starter_concepts ?? []
    const [name, setName] = useState('Kinds')
    const [root, setRoot] = useState('/Kinds')
    const [picked, setPicked] = useState<string[] | null>(null)
    const [pending, setPending] = useState(false)
    const chosen = picked ?? starters

    const submit = async () => {
        setPending(true)
        try {
            const model = await createModel({kind: 'concepts', name: name.trim()})
            for (const label of chosen) await createGroup(model.id, {slug: starterSlug(label), prompts: [label]})
            const wire = rootToWire(root)
            if (wire) await createService({service_type: 'grouping', config: {model_id: model.id, root: wire, primary: true}})
            onOpenChange(false)
            onCreated(model.id)
        } catch (err) {
            toast.error(apiErrorMessage(err))
        } finally {
            setPending(false)
            void qc.invalidateQueries({queryKey: ['tagging']})
            invalidatePicturesAndTags(qc)
        }
    }

    return (
        <Dialog open={open} onOpenChange={onOpenChange}>
            <DialogContent>
                <DialogHeader>
                    <DialogTitle>New concepts model</DialogTitle>
                    <DialogDescription>
                        Concepts sort pictures by what they show. Each starts from its text prompts and learns from
                        the pictures you tag under the primary tree.
                    </DialogDescription>
                </DialogHeader>
                <div className="space-y-3">
                    <div className="space-y-1.5">
                        <Label htmlFor="model-name">Name</Label>
                        <Input id="model-name" value={name} onChange={(e) => setName(e.target.value)} className="h-8"/>
                    </div>
                    <TagPathField label="Primary tree root (empty for none)" value={root} onChange={setRoot}/>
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
                    <Button variant="ghost" onClick={() => onOpenChange(false)}>Cancel</Button>
                    <Button onClick={() => void submit()} disabled={pending}>
                        {pending && <Loader2 className="mr-1.5 h-4 w-4 animate-spin"/>}
                        Create
                    </Button>
                </DialogFooter>
            </DialogContent>
        </Dialog>
    )
}
