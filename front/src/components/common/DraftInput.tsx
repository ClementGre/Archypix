import type {ComponentProps} from 'react'
import {Input} from '@/components/ui/input'
import {NumberInput} from '@/components/ui/number-input'
import {useDraftText} from '@/hooks/useDraftText'

type FieldProps = Omit<ComponentProps<'input'>, 'value' | 'onChange' | 'onFocus' | 'onBlur' | 'onKeyDown' | 'min' | 'max'>

const clamp = (n: number, min = -Infinity, max = Infinity) => Math.min(max, Math.max(min, n))

/**
 * A number that is always valid for its owner, yet can be emptied while it is typed. `empty` is what
 * an empty field stands for (`undefined` for an optional one); without it the previous value stays.
 */
export function NumberField<E extends number | undefined = number>({value, onChange, min, max, integer, ...props}: FieldProps & {
    value: number | E
    onChange: (v: number | E) => void
    empty?: E
    min?: number
    max?: number
    integer?: boolean
}) {
    const {empty, ...rest} = props
    const field = useDraftText<number | E>(value, {
        format: (v) => (v == null || Number.isNaN(v) ? '' : String(v)),
        parse: (text, entered) => {
            if (text === '') return 'empty' in props ? empty as E : entered
            const n = Number(text)
            return clamp(integer ? Math.round(n) : n, min, max)
        },
        onChange,
    })
    return <NumberInput min={min} max={max} {...rest} {...field}/>
}

/** A text that falls back to `empty` when it is left empty. */
export function TextField({value, onChange, empty, ...props}: FieldProps & {
    value: string
    onChange: (v: string) => void
    empty: string
}) {
    const field = useDraftText(value, {format: (v) => v, parse: (text) => text || empty, onChange})
    return <Input {...props} {...field}/>
}
