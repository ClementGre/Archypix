import {X} from 'lucide-react'
import {Badge} from '@/components/ui/badge'
import {Input} from '@/components/ui/input'
import {withPendingChip} from '@/lib/utils'

/** A list of short strings as removable chips plus an input adding one on Enter or blur. The
 *  pending text is the parent's, so a Save can include what is still being typed. */
export function ChipListInput({values, onChange, pending, onPending, normalize = (s) => s.trim(), placeholder, maxLength}: {
    values: string[]
    onChange: (next: string[]) => void
    pending: string
    onPending: (text: string) => void
    normalize?: (text: string) => string
    placeholder?: string
    maxLength?: number
}) {
    const add = () => {
        const next = withPendingChip(values, pending, normalize)
        if (next !== values) onChange(next)
        onPending('')
    }
    return (
        <div className="flex flex-wrap items-center gap-1.5">
            {values.map((v) => (
                <Badge key={v} variant="secondary" className="gap-1 pr-1 font-normal">
                    {v}
                    <button onClick={() => onChange(values.filter((x) => x !== v))}
                            className="rounded-full p-0.5 hover:bg-foreground/10" aria-label={`Remove ${v}`}>
                        <X className="h-2.5 w-2.5"/>
                    </button>
                </Badge>
            ))}
            <Input
                value={pending}
                onChange={(e) => onPending(e.target.value)}
                onKeyDown={(e) => e.key === 'Enter' && add()}
                onBlur={add}
                maxLength={maxLength}
                placeholder={placeholder}
                className="h-7 w-44 text-xs"
            />
        </div>
    )
}
