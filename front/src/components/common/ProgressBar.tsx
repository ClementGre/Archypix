import {cn} from '@/lib/utils'

export function ProgressBar({pct, className}: { pct: number; className?: string }) {
    return (
        <div className="h-2 w-full overflow-hidden rounded-full bg-muted">
            <div
                className={cn('h-full rounded-full bg-primary transition-all duration-200', className)}
                style={{width: `${Math.max(0, Math.min(100, pct))}%`}}
            />
        </div>
    )
}
