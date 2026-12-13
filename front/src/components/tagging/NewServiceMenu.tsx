import {Plus} from 'lucide-react'
import {Button} from '@/components/ui/button'
import {DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger,} from '@/components/ui/dropdown-menu'
import {TERMS} from '@/lib/terms'
import type {ServiceType} from '@/lib/types'
import {SERVICE_TYPE_LABEL} from './serviceTypes'

const ITEMS: [ServiceType, string][] = [
    ['rule', 'condition → tag'],
    ['segmentation', 'date ranges → tag'],
    ['grouping', 'smart group → tags'],
    ['shared_tag_mapping', 'share → tag'],
]

interface NewServiceMenuProps {
    onCreate: (type: ServiceType) => void
    isPending: boolean
}

export function NewServiceMenu({onCreate, isPending}: NewServiceMenuProps) {
    return (
        <DropdownMenu>
            <DropdownMenuTrigger asChild>
                <Button size="sm" disabled={isPending}>
                    <Plus className="mr-1.5 h-4 w-4"/>
                    {TERMS.newAutomation}
                </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
                {ITEMS.map(([type, hint]) => (
                    <DropdownMenuItem key={type} onSelect={() => onCreate(type)}>
                        {SERVICE_TYPE_LABEL[type]}
                        <span className="ml-2 text-xs text-muted-foreground">{hint}</span>
                    </DropdownMenuItem>
                ))}
            </DropdownMenuContent>
        </DropdownMenu>
    )
}
