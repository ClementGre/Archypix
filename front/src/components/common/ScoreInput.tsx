import {useState} from 'react'
import {NumberInput} from '@/components/ui/number-input'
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
    // The typed text is kept while it is what we emitted, so "12." is not reformatted mid-typing.
    const [text, setText] = useState(() => shown(value, scale))
    const [synced, setSynced] = useState<[typeof value, ScoreScale]>([value, scale])
    if (!Object.is(value, synced[0]) || scale !== synced[1]) {
        setSynced([value, scale])
        setText(shown(value, scale))
    }
    const edit = (t: string) => {
        const pct = Math.min(100, Math.max(0, Number(t)))
        const v = t === '' ? null : percentToScore(pct, scale)
        setText(t === '' || pct === Number(t) ? t : String(pct))
        setSynced([v, scale])
        onChange(v)
    }
    return (
        <div className={cn('flex items-center gap-1', className)}>
            <NumberInput step="1" min={0} max={100} value={text} className="h-7 text-xs"
                         placeholder={placeholder == null ? undefined : shown(placeholder, scale)}
                         onChange={(e) => edit(e.target.value)}/>
            <span className="text-xs text-muted-foreground">%</span>
        </div>
    )
}
