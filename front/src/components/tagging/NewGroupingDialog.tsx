import {useState} from 'react'
import {Loader2} from 'lucide-react'
import {toast} from 'sonner'
import {Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle} from '@/components/ui/dialog'
import {Button} from '@/components/ui/button'
import {useTaggingMutations, useTaggingServices} from '@/hooks/useTaggingServices'
import {apiErrorMessage} from '@/api/client'
import type {GroupingConfig} from '@/lib/types'
import {GroupingBasics} from './GroupingEditor'
import {SERVICE_TYPE_LABEL} from './serviceTypes'

/** Create a grouping tree (feature 40 §8): a model, a root, and primary by default on its first tree. */
export function NewGroupingDialog({open, onOpenChange, modelId, onCreated}: {
    open: boolean
    onOpenChange: (open: boolean) => void
    /** Preselects the model (the model page's *New tree*). */
    modelId?: string
    onCreated: (serviceId: string) => void
}) {
    const {data: services} = useTaggingServices()
    const {create} = useTaggingMutations()
    const [config, setConfig] = useState<GroupingConfig>({model_id: modelId ?? '', root: ''})
    const hasPrimary = (id: string) =>
        (services ?? []).some((s) => s.service_type === 'grouping' && s.config.model_id === id && s.config.primary)
    // A new model choice drops the explicit primary choice: primary by default on its first tree (§8).
    const set = (patch: Partial<GroupingConfig>) =>
        setConfig((c) => ({...c, ...(patch.model_id !== undefined ? {primary: undefined} : {}), ...patch}))
    const effective = {...config, primary: config.primary ?? (!!config.model_id && !hasPrimary(config.model_id))}

    const submit = () =>
        create.mutate(
            {service_type: 'grouping', config: effective},
            {
                onSuccess: (svc) => {
                    onOpenChange(false)
                    setConfig({model_id: modelId ?? '', root: ''})
                    onCreated(svc.id)
                },
                onError: (err) => toast.error(apiErrorMessage(err)),
            },
        )

    return (
        <Dialog open={open} onOpenChange={onOpenChange}>
            <DialogContent>
                <DialogHeader>
                    <DialogTitle>New {SERVICE_TYPE_LABEL.grouping.toLowerCase()}</DialogTitle>
                    <DialogDescription>Shows a smart group's groups as tags under one root.</DialogDescription>
                </DialogHeader>
                {open && <GroupingBasics config={effective} onChange={set}/>}
                <DialogFooter>
                    <Button variant="ghost" onClick={() => onOpenChange(false)}>Cancel</Button>
                    <Button onClick={submit} disabled={!config.model_id || !config.root || create.isPending}>
                        {create.isPending && <Loader2 className="mr-1.5 h-4 w-4 animate-spin"/>}
                        Create
                    </Button>
                </DialogFooter>
            </DialogContent>
        </Dialog>
    )
}
