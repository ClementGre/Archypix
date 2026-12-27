import type {CSSProperties, ReactNode} from 'react'
import {AlertTriangle} from 'lucide-react'
import {AppLink} from '@/components/common/AppLink'
import {Badge} from '@/components/ui/badge'
import {ServiceActions} from './ServiceActions'
import type {ServiceDetailResponse} from '@/lib/types'
import {TagPath} from '@/lib/utils'
import {TERMS} from '@/lib/terms'
import {SERVICE_TYPE_COLOR as TYPE_COLOR, SERVICE_TYPE_LABEL as TYPE_LABEL} from './serviceTypes'

function itemCount(service: ServiceDetailResponse): string {
    switch (service.service_type) {
        case 'rule': {
            const n = service.rules.length
            return `${n} rule${n !== 1 ? 's' : ''}`
        }
        case 'segmentation': {
            const n = service.config.bands.length
            return `${n} band${n !== 1 ? 's' : ''}`
        }
        case 'shared_tag_mapping': {
            const n = service.assign_tags.length
            return `${n} tag${n !== 1 ? 's' : ''}`
        }
        case 'grouping':
            return `${TagPath.toDisplay(service.config.root)}${service.config.primary ? ` · ${TERMS.mainView.toLowerCase()}` : ''}`
    }
}

interface ServiceRowProps {
    service: ServiceDetailResponse
    selected: boolean
    /** Drag-handle node (pipeline rows only); omitted for non-reorderable mappings. */
    dragHandle?: ReactNode
    setNodeRef?: (el: HTMLElement | null) => void
    style?: CSSProperties
}

/** A compact, selectable row in the left-pane service list. */
export function ServiceRow({
                               service,
                               selected,
                               dragHandle,
                               setNodeRef,
                               style
                           }: ServiceRowProps) {
    const broken = service.service_type === 'shared_tag_mapping' && service.is_broken

    return (
        <div
            ref={setNodeRef}
            style={style}
            className={`relative flex items-center gap-2 rounded-md border px-2 py-2 text-sm transition-colors ${
                selected ? 'border-primary bg-primary/5' : 'bg-card hover:bg-muted/50'
            }`}
        >
            {dragHandle}
            <Badge variant="secondary" className={`shrink-0 border-0 text-[11px] font-medium ${TYPE_COLOR[service.service_type]}`}>
                {TYPE_LABEL[service.service_type]}
            </Badge>
            <div className="min-w-0 flex-1">
                <AppLink to={`/tagging/${service.id}`} draggable={false}
                         className={`stretched-link block truncate ${service.name ? '' : 'italic text-muted-foreground'} ${service.enabled ? '' : 'opacity-50'}`}>
                    {service.name || `Unnamed ${TYPE_LABEL[service.service_type].toLowerCase()}`}
                </AppLink>
                <div className="flex items-center gap-1.5 text-[11px] text-muted-foreground">
                    {itemCount(service)}
                    {!service.enabled && <span>· disabled</span>}
                    {service.last_error_msg && (
                        <span className="relative z-[1] inline-flex items-center gap-0.5 text-red-500" title={service.last_error_msg}>
                            <AlertTriangle className="h-3 w-3"/> error
                        </span>
                    )}
                    {broken && (
                        <span className="inline-flex items-center gap-0.5 text-red-500">
                            <AlertTriangle className="h-3 w-3"/> broken
                        </span>
                    )}
                </div>
            </div>
            <ServiceActions service={service}/>
        </div>
    )
}
