import {forwardRef} from 'react'
import {Check, FilePen, GalleryThumbnails, type LucideIcon, ScanSearch, Tags} from 'lucide-react'
import {AppLink} from '@/components/common/AppLink'
import {Popover, PopoverContent, PopoverTrigger} from '@/components/ui/popover'
import {useActivity} from '@/hooks/useActivity'
import {useFits} from '@/hooks/useFits'
import {TERMS} from '@/lib/terms'
import type {Activity} from '@/lib/types'
import {cn} from '@/lib/utils'

interface Kind {
    key: keyof Activity
    label: string
    icon: LucideIcon
}

/** In the order they are announced: the quick work first, analysis can take hours. */
const KINDS: Kind[] = [
    {key: 'tagging', label: TERMS.updatingTags, icon: Tags},
    {key: 'metadata_writes', label: TERMS.savingMetadata, icon: FilePen},
    {key: 'thumbnails', label: TERMS.creatingThumbnails, icon: GalleryThumbnails},
    {key: 'analysis', label: TERMS.analyzingPhotos, icon: ScanSearch},
]

const waiting = (n: number) => (n ? `${n.toLocaleString()} waiting` : 'done')

/** Status bar: the background work still waiting, so the user knows how fresh the page is. */
export function ActivityStatus() {
    const activity = useActivity()
    if (!activity) return null
    const first = KINDS.find((k) => activity[k.key] > 0)
    if (first) return <Busy activity={activity} first={first}/>
    return (
        <span className="hidden flex-1 items-center gap-1 sm:flex" title="No background work is waiting">
            <Check className="h-3 w-3"/> Up to date
        </span>
    )
}

const Counts = forwardRef<HTMLSpanElement, { kinds: Kind[]; activity: Activity; className?: string }>(
    ({kinds, activity, className}, ref) => (
        <span ref={ref} className={cn('flex w-max items-center gap-3', className)}>
            {kinds.map(({key, icon: Icon}) => (
                <span key={key} className={cn('flex items-center gap-1', !activity[key] && 'opacity-50')}>
                    <Icon className={cn('h-3 w-3', activity[key] > 0 && 'text-primary')}/>
                    <span className="tabular-nums">{activity[key].toLocaleString()}</span>
                </span>
            ))}
        </span>
    ))
Counts.displayName = 'Counts'

/** One button for every kind: the pop-up says what each icon stands for. */
function Busy({activity, first}: { activity: Activity; first: Kind }) {
    const {room, content, fits} = useFits()
    // Analysis may be off on this server: it only shows while it has work.
    const shown = KINDS.filter((k) => k.key !== 'analysis' || activity.analysis > 0)

    return (
        <div ref={room} className="relative flex h-full min-w-10 flex-1 items-center">
            <Popover>
                <PopoverTrigger className="flex h-full items-center transition-colors hover:text-foreground" title="Show background work"
                                aria-label={`Background work: ${shown.map((k) => `${k.label}, ${waiting(activity[k.key])}`).join('; ')}`}>
                    <Counts ref={content} kinds={shown} activity={activity} className={fits ? undefined : 'invisible absolute'}/>
                    {!fits && <Counts kinds={[first]} activity={activity}/>}
                </PopoverTrigger>
                <PopoverContent side="top" align="start" className="w-64 space-y-2 p-3 text-xs">
                    <p className="text-muted-foreground">Still working on your photos. The page refreshes when it is done.</p>
                    <ul className="space-y-1">
                        {shown.map(({key, label, icon: Icon}) => (
                            <li key={key} className={cn('flex items-center gap-2', !activity[key] && 'text-muted-foreground')}>
                                <Icon className="h-3.5 w-3.5"/>
                                {key === 'analysis'
                                    ? <AppLink to="/models" className="hover:underline">{label}</AppLink>
                                    : label}
                                <span className="ml-auto tabular-nums">{waiting(activity[key])}</span>
                            </li>
                        ))}
                    </ul>
                </PopoverContent>
            </Popover>
        </div>
    )
}
