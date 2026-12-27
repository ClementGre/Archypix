import {NumberInput} from '@/components/ui/number-input'
import {useDraftText} from '@/hooks/useDraftText'
import {percentToScore, type ScoreScale, scoreToPercent} from '@/lib/models'
import {cn} from '@/lib/utils'

const shown = (v: number | null | undefined, scale: ScoreScale) =>
    v == null || Number.isNaN(v) ? '' : String(Number(scoreToPercent(v, scale).toFixed(1)))

/** A score threshold edited as a percentage (`ScoreScale`); `value` and `onChange` carry the raw score. */
export function ScoreInput({value, scale, onChange, placeholder, className}: {
    value: number | null | undefined
    scale: ScoreScale
    onChange: (v: number | null) => void
    /** A raw score, shown as a percentage. */
    placeholder?: number
    className?: string
}) {
    const field = useDraftText<number | null>(value ?? null, {
        format: (v) => shown(v, scale),
        parse: (text) => (text === '' ? null : percentToScore(Math.min(100, Math.max(0, Number(text))), scale)),
        onChange,
    })
    return (
        <div className={cn('flex items-center gap-1', className)}>
            <NumberInput step="1" min={0} max={100} className="h-7 text-xs"
                         placeholder={placeholder == null ? undefined : shown(placeholder, scale)} {...field}/>
            <span className="text-xs text-muted-foreground">%</span>
        </div>
    )
}
