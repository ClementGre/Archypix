import {useState} from 'react'
import {TERMS} from '@/lib/terms'
import {useNavigate, useParams} from 'react-router-dom'
import {useMutation} from '@tanstack/react-query'
import {Play} from 'lucide-react'
import {toast} from 'sonner'
import {Button} from '@/components/ui/button'
import {Skeleton} from '@/components/ui/skeleton'
import {NewServiceMenu} from '@/components/tagging/NewServiceMenu'
import {NewMappingDialog} from '@/components/tagging/NewMappingDialog'
import {NewGroupingDialog} from '@/components/tagging/NewGroupingDialog'
import {SharedMappingSection} from '@/components/tagging/SharedMappingSection'
import {PipelineList, type PipelineService} from '@/components/tagging/PipelineList'
import {ServiceEditor} from '@/components/tagging/ServiceEditor'
import {Section} from '@/components/photos/detail/Section'
import {useTaggingMutations, useTaggingServices} from '@/hooks/useTaggingServices'
import {wakePipeline} from '@/api/pictures'
import {apiErrorMessage} from '@/api/client'
import {useUnsavedChanges} from '@/stores/unsavedChanges'
import type {ServiceType, SharedTagMappingServiceDetail} from '@/lib/types'

export default function TaggingPage() {
    const {id: selectedId} = useParams<{ id: string }>()
    const navigate = useNavigate()
    const {data: services, isLoading, error} = useTaggingServices()
    const {create} = useTaggingMutations()
    const [mappingDialogOpen, setMappingDialogOpen] = useState(false)
    const [groupingDialogOpen, setGroupingDialogOpen] = useState(false)

    // Switching service goes through the open editor's unsaved-changes guard.
    const select = (id: string | null) =>
        useUnsavedChanges.getState().guard(() => navigate(id ? `/tagging/${id}` : '/tagging'))

    const forceRun = useMutation({
        mutationFn: wakePipeline,
        onSuccess: () => toast.success('Automations re-run'),
        onError: (err) => toast.error(apiErrorMessage(err)),
    })

    const handleCreate = (service_type: ServiceType) => {
        if (service_type === 'shared_tag_mapping') {
            setMappingDialogOpen(true)
            return
        }
        if (service_type === 'grouping') {
            setGroupingDialogOpen(true)
            return
        }
        create.mutate(
            {service_type, prune_shadowed_manual_tags: true},
            {onSuccess: (svc) => select(svc.id), onError: (err) => toast.error(apiErrorMessage(err))},
        )
    }

    const all = services ?? []
    const mappingServices = all.filter((s): s is SharedTagMappingServiceDetail => s.service_type === 'shared_tag_mapping')
    const pipelineServices = all
        .filter((s): s is PipelineService => s.service_type !== 'shared_tag_mapping')
        .sort((a, b) => a.position - b.position)
    const selected = all.find((s) => s.id === selectedId) ?? null

    return (
        <div className="flex md:h-full">
            {/* Panes scroll on md+ only: below md the document scrolls, which sticky headers rely on. */}
            <div className={`${selected ? 'hidden lg:flex' : 'flex'} w-full shrink-0 flex-col border-r bg-sidebar md:overflow-y-auto lg:w-96`}>
                <div className="flex items-center justify-between gap-2 border-b p-4">
                    <div>
                        <h1 className="text-base font-semibold">{TERMS.automations}</h1>
                        <p className="text-xs text-muted-foreground">Auto-tag your photos. Drag to reorder.</p>
                    </div>
                    <div className="flex items-center gap-1.5">
                        <Button variant="outline" size="icon" className="h-8 w-8" onClick={() => forceRun.mutate()} disabled={forceRun.isPending}
                                title="Re-run automations now">
                            <Play className="h-3.5 w-3.5"/>
                        </Button>
                        <NewServiceMenu onCreate={handleCreate} isPending={create.isPending}/>
                    </div>
                </div>

                <div className="flex-1 space-y-5 p-3">
                    {isLoading && (
                        <div className="space-y-2">
                            <Skeleton className="h-12 w-full"/>
                            <Skeleton className="h-12 w-full"/>
                            <Skeleton className="h-12 w-full"/>
                        </div>
                    )}
                    {error && !isLoading && (
                        <div
                            className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">{apiErrorMessage(error)}</div>
                    )}

                    {!isLoading && !error && (
                        <>
                            <Section
                                id="rules-segments"
                                title="Rules, calendars & smart group views"
                                count={pipelineServices.length}
                                defaultOpen={true}
                            >
                                <PipelineList services={pipelineServices} selectedId={selectedId ?? null} onSelect={select}/>
                            </Section>
                            {mappingServices.length > 0 && (
                                <Section
                                    id="tagging-shared-mappings"
                                    title={`${TERMS.sharedAlbumFiling} · runs first`}
                                    count={mappingServices.length}
                                    defaultOpen={false}
                                >
                                    <SharedMappingSection services={mappingServices} selectedId={selectedId ?? null} onSelect={select}/>
                                </Section>
                            )}
                            {all.length === 0 && (
                                <p className="rounded-lg border border-dashed py-10 text-center text-sm text-muted-foreground">
                                    No automations yet. Create one with &ldquo;{TERMS.newAutomation}&rdquo;.
                                </p>
                            )}
                        </>
                    )}
                </div>
            </div>

            {/* Right pane — editor */}
            <div className={`${selected ? 'block' : 'hidden lg:block'} min-w-0 flex-1`}>
                {selected ? (
                    <ServiceEditor
                        key={selected.id}
                        service={selected}
                        onBack={() => select(null)}
                        onDeleted={() => navigate('/tagging')}
                    />
                ) : (
                    <div className="hidden h-full items-center justify-center text-sm text-muted-foreground lg:flex">Select an automation to edit
                        it.</div>
                )}
            </div>

            <NewGroupingDialog open={groupingDialogOpen} onOpenChange={setGroupingDialogOpen} onCreated={select}/>
            <NewMappingDialog
                open={mappingDialogOpen}
                onOpenChange={setMappingDialogOpen}
                mappedShareIds={mappingServices.map((s) => s.incoming_share_id)}
                onCreated={select}
            />
        </div>
    )
}
