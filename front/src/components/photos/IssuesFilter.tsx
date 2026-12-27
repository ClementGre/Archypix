// Metadata-completeness filter (feature 29 §4/§8), a grid-header dropdown next to the TrashToggle.
// Each of GPS and capture-date is an independent three-state filter — Any / Present / Missing — so
// the user can both hunt for problem pictures (Missing) *and* isolate the good anchors (Present, the
// invert). Possibly incomplete files (feature 45) are a third one, read as Any / Yes / No.

import {CalendarClock, FileWarning, MapPin, SlidersHorizontal, Wrench} from 'lucide-react'
import {useGalleryParams} from '@/hooks/useGalleryParams'
import {useFixReference} from '@/stores/fixReference'
import {useReferencePhase} from '@/hooks/useReferencePhase'
import {Button} from '@/components/ui/button'
import {DropdownMenu, DropdownMenuContent, DropdownMenuLabel, DropdownMenuSeparator, DropdownMenuTrigger,} from '@/components/ui/dropdown-menu'
import type {FixMode, PresenceFilter} from '@/lib/types'
import {TERMS} from '@/lib/terms'
import {cn} from '@/lib/utils'

const STATES: PresenceFilter[] = ['any', 'present', 'missing']
const PRESENCE_LABELS: Record<PresenceFilter, string> = {any: 'Any', present: 'Present', missing: 'Missing'}
const YES_NO_LABELS: Record<PresenceFilter, string> = {any: 'Any', present: 'Yes', missing: 'No'}

/** One labelled three-state row; `problem` is the state shown in red. */
function PresenceRow({
                         Icon,
                         label,
                         value,
                         onChange,
                         labels = PRESENCE_LABELS,
                         problem = 'missing',
                     }: {
    Icon: typeof MapPin
    label: string
    value: PresenceFilter
    onChange: (v: PresenceFilter) => void
    labels?: Record<PresenceFilter, string>
    problem?: PresenceFilter
}) {
    return (
        <div className="flex items-center gap-2 px-2 py-1.5">
            <Icon className="h-4 w-4 shrink-0 text-muted-foreground"/>
            <span className="flex-1 text-sm">{label}</span>
            <div className="flex items-center gap-0.5 rounded-md border border-border p-0.5">
                {STATES.map((v) => (
                    <button
                        key={v}
                        type="button"
                        onClick={() => onChange(v)}
                        aria-pressed={value === v}
                        className={cn(
                            'rounded px-1.5 py-0.5 text-xs transition-colors',
                            value === v
                                ? v === problem
                                    ? 'bg-destructive/15 text-destructive'
                                    : 'bg-primary/15 text-primary'
                                : 'text-muted-foreground hover:text-foreground',
                        )}
                    >
                        {labels[v]}
                    </button>
                ))}
            </div>
        </div>
    )
}

const FIX_STATES: { value: FixMode | null; label: string }[] = [
    {value: null, label: 'Off'},
    {value: 'gps', label: 'GPS'},
    {value: 'date', label: 'Date'},
]

/** Fix-tools enablement row (feature 30 §3): Off / GPS / Date — turns on the guided fix surface. */
function FixRow({value, onChange}: { value: FixMode | null; onChange: (v: FixMode | null) => void }) {
    return (
        <div className="flex items-center gap-2 px-2 py-1.5">
            <Wrench className="h-4 w-4 shrink-0 text-muted-foreground"/>
            <span className="flex-1 text-sm">Fix tools</span>
            <div className="flex items-center gap-0.5 rounded-md border border-border p-0.5">
                {FIX_STATES.map(({value: v, label: l}) => (
                    <button
                        key={l}
                        type="button"
                        onClick={() => onChange(v)}
                        aria-pressed={value === v}
                        className={cn(
                            'rounded px-1.5 py-0.5 text-xs transition-colors',
                            value === v ? 'bg-primary/15 text-primary' : 'text-muted-foreground hover:text-foreground',
                        )}
                    >
                        {l}
                    </button>
                ))}
            </div>
        </div>
    )
}

export function IssuesFilter() {
    const {params, update} = useGalleryParams()
    const {exit} = useReferencePhase()

    // Switch/clear fix mode: mid reference-picking, restore the pre-phase filters and set the new
    // mode atomically; otherwise just write the `fix` param.
    const setFix = (v: FixMode | null) => {
        if (useFixReference.getState().active) exit(v)
        else update({fix: v})
    }

    // Setting a per-field state clears the `missing_any` OR (they are mutually exclusive server-side).
    const activeCount = (params.gps !== 'any' ? 1 : 0) + (params.captureDate !== 'any' ? 1 : 0)
        + (params.incomplete !== 'any' ? 1 : 0)
    const filtering = activeCount > 0 || params.missingAny || params.fix !== null

    const summary = params.fix
        ? `Fix ${params.fix === 'gps' ? 'GPS' : 'date'}`
        : activeCount === 0
            ? params.missingAny ? 'Any issue' : 'Metadata'
            : activeCount + (params.missingAny ? 1 : 0) > 1
                ? `${activeCount + (params.missingAny ? 1 : 0)} filters`
                : params.gps !== 'any'
                    ? `GPS ${params.gps}`
                    : params.captureDate !== 'any'
                        ? `Date ${params.captureDate}`
                        : `${TERMS.possiblyIncomplete}${params.incomplete === 'missing' ? ': no' : ''}`

    return (
        <DropdownMenu>
            <DropdownMenuTrigger asChild>
                <Button
                    variant="outline"
                    size="sm"
                    aria-label="Metadata filter"
                    className={cn(
                        'gap-1.5 text-xs font-normal',
                        filtering ? 'border-primary/50 text-primary' : 'text-muted-foreground',
                    )}
                >
                    <SlidersHorizontal className="h-3.5 w-3.5"/>
                    <span className="hidden sm:inline">{summary}</span>
                </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="w-72">
                <DropdownMenuLabel>Metadata</DropdownMenuLabel>
                <PresenceRow
                    Icon={MapPin}
                    label="GPS"
                    value={params.gps}
                    onChange={(v) => update({gps: v, missingAny: false})}
                />
                <PresenceRow
                    Icon={CalendarClock}
                    label="Capture date"
                    value={params.captureDate}
                    onChange={(v) => update({captureDate: v, missingAny: false})}
                />
                <DropdownMenuSeparator/>
                <button
                    type="button"
                    onClick={() => update({gps: 'any', captureDate: 'any', missingAny: !params.missingAny})}
                    className={cn(
                        'flex w-full items-center gap-2 px-2 py-1.5 text-sm transition-colors hover:bg-accent',
                        params.missingAny && 'text-primary',
                    )}
                >
                    <span className="flex-1 text-left">Any issue (missing either)</span>
                    <span
                        className={cn(
                            'h-3.5 w-3.5 rounded-sm border',
                            params.missingAny ? 'border-primary bg-primary' : 'border-border',
                        )}
                    />
                </button>
                <DropdownMenuSeparator/>
                <PresenceRow
                    Icon={FileWarning}
                    label={TERMS.possiblyIncomplete}
                    value={params.incomplete}
                    onChange={(v) => update({incomplete: v})}
                    labels={YES_NO_LABELS}
                    problem="present"
                />
                <DropdownMenuSeparator/>
                {/* Fix tools (feature 30): highlights problem pictures + adds the fix section to the
                    details panel. Switching mode / turning off abandons any reference-picking phase. */}
                <FixRow value={params.fix} onChange={setFix}/>
            </DropdownMenuContent>
        </DropdownMenu>
    )
}
