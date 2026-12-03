import type {ReactNode} from 'react'
import {Info} from 'lucide-react'
import {Button} from '@/components/ui/button'
import {Popover, PopoverContent, PopoverTrigger} from '@/components/ui/popover'
import {cn} from '@/lib/utils'

/** An (i) button opening a short explanation. */
export function InfoPopover({children, label = 'More info', className, contentClassName, align = 'start'}: {
    children: ReactNode
    label?: string
    className?: string
    contentClassName?: string
    align?: 'start' | 'center' | 'end'
}) {
    return (
        <Popover>
            <PopoverTrigger asChild>
                <Button variant="ghost" size="icon" aria-label={label}
                        className={cn('h-5 w-5 shrink-0 align-middle text-muted-foreground', className)}>
                    <Info className="h-3.5 w-3.5"/>
                </Button>
            </PopoverTrigger>
            <PopoverContent className={cn('w-72 text-xs', contentClassName)} align={align}>
                {children}
            </PopoverContent>
        </Popover>
    )
}
