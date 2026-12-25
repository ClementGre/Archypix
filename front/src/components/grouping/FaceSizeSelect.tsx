import {useState} from 'react'
import {ScoreInput} from '@/components/common/ScoreInput'
import {Label} from '@/components/ui/label'
import {Select, SelectContent, SelectItem, SelectTrigger, SelectValue} from '@/components/ui/select'
import {FACE_SIZE_FLOOR, FACE_SIZE_PRESETS, faceSizeLabel} from '@/lib/faces'
import {cn} from '@/lib/utils'

const ANY = 'any'
const CUSTOM = 'custom'

/** The minimum face size of a people view or rule condition (feature 44 §7); undefined: any size. */
export function FaceSizeSelect({value, onChange, compact}: {
    value: number | undefined
    onChange: (v: number | undefined) => void
    compact?: boolean
}) {
    // The custom field as typed, emptied or 0 included: both mean any size. Dropped once the value moves elsewhere.
    const [typed, setTyped] = useState<{ v: number | null } | null>(null)
    const custom = typed && (typed.v || undefined) === value
        ? typed
        : value != null && !FACE_SIZE_PRESETS.some((p) => p.min === value) ? {v: value} : null
    const type = (v: number | null) => {
        setTyped({v})
        onChange(v || undefined)
    }
    const pick = (key: string) => {
        if (key === CUSTOM) return type(value ?? FACE_SIZE_PRESETS[0].min)
        setTyped(null)
        onChange(key === ANY ? undefined : Number(key))
    }

    const control = (
        <div className="flex flex-wrap items-center gap-2">
            <Select value={custom ? CUSTOM : value == null ? ANY : String(value)} onValueChange={pick}>
                <SelectTrigger aria-label="Smallest face to count" className={cn('text-xs', compact ? 'h-7 w-44' : 'h-8 w-56')}>
                    <SelectValue/>
                </SelectTrigger>
                <SelectContent>
                    <SelectItem value={ANY}>Any size</SelectItem>
                    {FACE_SIZE_PRESETS.map((p) => (
                        <SelectItem key={p.min} value={String(p.min)}>{p.label} ({faceSizeLabel(p.min)})</SelectItem>
                    ))}
                    <SelectItem value={CUSTOM}>Custom…</SelectItem>
                </SelectContent>
            </Select>
            {custom && <ScoreInput value={custom.v} scale="linear" onChange={type} className="w-24"/>}
        </div>
    )
    if (compact) return control

    return (
        <div className="space-y-1">
            <Label className="text-xs text-muted-foreground">Smallest face to count</Label>
            <div className="flex items-center gap-3">
                {/* A 3:2 picture and a square of the chosen share of its area: side = size · √(2/3) of the width. */}
                <div aria-hidden className="flex aspect-[3/2] w-20 shrink-0 items-center justify-center overflow-hidden rounded border bg-muted">
                    {value != null && (
                        <div className="aspect-square rounded-sm bg-primary/60" style={{width: `${value * Math.sqrt(2 / 3) * 100}%`}}/>
                    )}
                </div>
                {control}
            </div>
            <p className="text-[11px] text-muted-foreground">
                Smaller faces are ignored, unless you tagged the person yourself. The smart group still lists every picture.
                {value != null && value < FACE_SIZE_FLOOR && ' Faces this small are rarely recognised anyway.'}
            </p>
        </div>
    )
}
