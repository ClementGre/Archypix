import {useState} from 'react'
import {TERMS} from '@/lib/terms'
import {Link, useNavigate} from 'react-router-dom'
import {Boxes, Plus} from 'lucide-react'
import {Badge} from '@/components/ui/badge'
import {Button} from '@/components/ui/button'
import {Skeleton} from '@/components/ui/skeleton'
import {NewModelDialog} from '@/components/grouping/NewModelDialog'
import {MlProgress} from '@/components/grouping/MlProgress'
import {useGroupingModels} from '@/hooks/useGrouping'
import {useTaggingServices} from '@/hooks/useTaggingServices'
import {apiErrorMessage} from '@/api/client'
import {TagPath} from '@/lib/utils'
import {MODEL_KIND_LABEL} from '@/lib/models'

/** `/models` (feature 40 §16): the user's grouping models, each with its trees' roots. */
export default function ModelsPage() {
    const navigate = useNavigate()
    const {data, isLoading, error} = useGroupingModels()
    const {data: services} = useTaggingServices()
    const [open, setOpen] = useState(false)

    const rootsOf = (modelId: string) =>
        (services ?? []).flatMap((s) => (s.service_type === 'grouping' && s.config.model_id === modelId ? [s.config] : []))

    return (
        <div className="mx-auto max-w-3xl space-y-4 p-5">
            <div className="flex items-center justify-between gap-2">
                <div>
                    <h1 className="text-base font-semibold">{TERMS.smartGroups}</h1>
                    <p className="text-xs text-muted-foreground">Group your pictures by what they show, projected as tags.</p>
                </div>
                <Button size="sm" onClick={() => setOpen(true)}>
                    <Plus className="mr-1.5 h-4 w-4"/> {TERMS.newSmartGroup}
                </Button>
            </div>
            <MlProgress/>
            {isLoading && <Skeleton className="h-16 w-full"/>}
            {error && <p className="text-sm text-destructive">{apiErrorMessage(error)}</p>}
            {data && data.models.length === 0 && (
                <p className="rounded-lg border border-dashed py-10 text-center text-sm text-muted-foreground">
                    No smart groups yet. Create one with “{TERMS.newSmartGroup}”.
                </p>
            )}
            <div className="space-y-2">
                {data?.models.map((m) => (
                    <Link key={m.id} to={`/models/${m.id}`}
                          className="flex items-center gap-3 rounded-lg border p-3 transition-colors hover:bg-muted/50">
                        <Boxes className="h-5 w-5 shrink-0 text-muted-foreground"/>
                        <div className="min-w-0 flex-1">
                            <div className="truncate text-sm font-medium">{m.name || TERMS.unnamedSmartGroup}</div>
                            <div className="flex flex-wrap gap-1.5 text-[11px] text-muted-foreground">
                                {rootsOf(m.id).map((c) => (
                                    <span key={c.root} className="font-mono">
                                        {TagPath.toDisplay(c.root)}{c.primary ? ` (${TERMS.mainView.toLowerCase()})` : ''}
                                    </span>
                                ))}
                                {rootsOf(m.id).length === 0 && <span>No view</span>}
                            </div>
                        </div>
                        <Badge variant="secondary">{MODEL_KIND_LABEL[m.kind]}</Badge>
                    </Link>
                ))}
            </div>
            <NewModelDialog open={open} onOpenChange={setOpen} onCreated={(id) => navigate(`/models/${id}`)}/>
        </div>
    )
}
