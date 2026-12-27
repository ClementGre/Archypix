import {Check, Loader2, ScanSearch} from 'lucide-react'
import {AppLink} from '@/components/common/AppLink'
import {Popover, PopoverContent, PopoverTrigger} from '@/components/ui/popover'
import {useActivity} from '@/hooks/useActivity'
import {TERMS} from '@/lib/terms'
import type {Activity} from '@/lib/types'

/** In the order they are announced: the quick work first, analysis can take hours. */
const KINDS: { key: keyof Activity; label: string; to?: string }[] = [
    {key: 'tagging', label: TERMS.updatingTags},
    {key: 'metadata_writes', label: TERMS.savingMetadata},
    {key: 'thumbnails', label: TERMS.creatingThumbnails},
    {key: 'analysis', label: TERMS.analyzingPhotos, to: '/models'},
]

/** Status bar: the background work still waiting, so the user knows how fresh the page is. */
export function ActivityStatus() {
    const activity = useActivity()
    if (!activity) return null
    const busy = KINDS.filter((k) => activity[k.key] > 0)
    if (!busy.length) {
        return (
            <span className="hidden items-center gap-1 sm:flex" title="No background work is waiting">
                <Check className="h-3 w-3"/> Up to date
            </span>
        )
    }
    const [first] = busy
    // Analysis alone runs for hours: no spinner.
    const Icon = first.key === 'analysis' ? ScanSearch : Loader2
    return (
        <Popover>
            <PopoverTrigger className="flex items-center gap-1 transition-colors hover:text-foreground"
                            aria-label={`${first.label}: ${activity[first.key].toLocaleString()} waiting. Show all background work`}>
                <Icon className={first.key === 'analysis' ? 'h-3 w-3' : 'h-3 w-3 animate-spin'}/>
                <span className="hidden sm:inline">{first.label} ·</span>
                <span className="tabular-nums">{activity[first.key].toLocaleString()}</span>
            </PopoverTrigger>
            <PopoverContent side="top" align="start" className="w-64 space-y-2 p-3 text-xs">
                <p className="text-muted-foreground">Still working on your photos. The page refreshes when it is done.</p>
                <ul className="space-y-1">
                    {busy.map(({key, label, to}) => (
                        <li key={key} className="flex justify-between gap-3">
                            {to ? <AppLink to={to} className="hover:underline">{label}</AppLink> : <span>{label}</span>}
                            <span className="tabular-nums">{activity[key].toLocaleString()}</span>
                        </li>
                    ))}
                </ul>
            </PopoverContent>
        </Popover>
    )
}
