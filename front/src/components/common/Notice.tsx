import type {ReactNode} from 'react'
import type {LucideIcon} from 'lucide-react'
import {cn} from '@/lib/utils'

const TONES = {
    info: 'border-primary/30 bg-primary/10',
    warning: 'border-amber-500/30 bg-amber-500/10 text-amber-700 dark:text-amber-500',
    error: 'border-destructive/40 bg-destructive/10 text-destructive',
}

/** A boxed message in a form or card. */
export function Notice({tone, icon: Icon, children}: { tone: keyof typeof TONES; icon: LucideIcon; children: ReactNode }) {
    return (
        <div className={cn('flex items-start gap-2 rounded-md border px-3 py-2.5 text-sm', TONES[tone])}>
            <Icon className="mt-0.5 h-4 w-4 shrink-0"/>
            <span className="min-w-0">{children}</span>
        </div>
    )
}
