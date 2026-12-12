import {type ReactNode, useState} from 'react'
import {ChevronRight} from 'lucide-react'
import {useAdvancedUi} from '@/hooks/useSettings'
import {cn} from '@/lib/utils'

/** Engine-level settings: shown as-is in advanced mode, folded behind a toggle in simple mode
 *  (feature 41 §3.4) — never removed, so a user can open them in place. */
export function Advanced({children, label = 'Advanced', className}: {
    children: ReactNode
    label?: string
    className?: string
}) {
    const [advanced] = useAdvancedUi()
    const [open, setOpen] = useState(false)
    if (advanced) return <>{children}</>
    return (
        <div className={className}>
            <button type="button" onClick={() => setOpen(!open)}
                    className="flex items-center gap-1 text-xs font-medium text-muted-foreground hover:text-foreground">
                <ChevronRight className={cn('h-3.5 w-3.5 transition-transform', open && 'rotate-90')}/>
                {label}
            </button>
            {open && <div className="mt-2 space-y-3">{children}</div>}
        </div>
    )
}
