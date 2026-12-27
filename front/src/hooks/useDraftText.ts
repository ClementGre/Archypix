import {type ChangeEvent, type KeyboardEvent, useState} from 'react'

/**
 * The text of a field whose value is always valid. While it is edited the text is free, so it can be
 * emptied and retyped; `onChange` gets what `parse` makes of it, and leaving the field (or Enter)
 * shows that value. `parse` also gets the value the field had when it was entered.
 */
export function useDraftText<T>(value: T, {format, parse, onChange}: {
    format: (v: T) => string
    parse: (text: string, entered: T) => T
    onChange: (v: T) => void
}) {
    const shown = format(value)
    const [entered, setEntered] = useState(value)
    const [draft, setDraft] = useState({text: shown, shown})
    if (draft.shown !== shown) setDraft({text: shown, shown})
    const settle = () => setDraft({text: shown, shown})

    return {
        value: draft.text,
        onFocus: () => setEntered(value),
        onBlur: settle,
        onKeyDown: (e: KeyboardEvent) => {
            if (e.key === 'Enter') settle()
        },
        onChange: (e: ChangeEvent<HTMLInputElement>) => {
            const next = parse(e.target.value, entered)
            setDraft({text: e.target.value, shown: format(next)})
            onChange(next)
        },
    }
}
