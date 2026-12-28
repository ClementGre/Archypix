import {useMemo, useState} from 'react'
import {toast} from 'sonner'
import {notify} from '@/stores/history'
import {apiErrorMessage} from '@/api/client'
import {useSettings, useUpdateSettings} from '@/hooks/useSettings'
import type {UserSettings} from '@/lib/types'

/** A local draft of `source` (which must be memoized), re-seeded whenever the server state changes. */
export function useDraft<T extends object>(source: T | undefined) {
    const [draft, setDraft] = useState(source)
    const [seen, setSeen] = useState(source)
    if (source !== seen) {
        setSeen(source)
        setDraft(source)
    }
    const dirty = !!source && !!draft && (Object.keys(source) as (keyof T)[]).some((k) => draft[k] !== source[k])
    return {
        draft,
        set: (patch: Partial<T>) => setDraft((d) => d && {...d, ...patch}),
        dirty,
        discard: () => setDraft(source),
    }
}

type DraftKey = 'versioning_mode' | 'trash_retention_days' | 'hemisphere' | 'sensitive_display_mode'

/** A draft of some user settings; `bar` feeds a `SaveBar`. `keys` must be a constant. */
export function useSettingsDraft<K extends DraftKey>(keys: readonly K[], validate?: (d: Pick<UserSettings, K>) => string | null) {
    const {data: settings} = useSettings()
    const update = useUpdateSettings()
    const source = useMemo(
        () => settings && (Object.fromEntries(keys.map((k) => [k, settings[k]])) as Pick<UserSettings, K>),
        // eslint-disable-next-line react-hooks/exhaustive-deps -- keys is a constant
        [settings],
    )
    const {draft, set, dirty, discard} = useDraft(source)
    const save = () => {
        if (!draft) return
        const error = validate?.(draft)
        if (error) return void toast.error(error)
        update.mutate(draft, {
            onSuccess: () => notify('Changes saved'),
            onError: (e) => toast.error('Could not save changes', {description: apiErrorMessage(e)}),
        })
    }
    return {draft, set, bar: {dirty, busy: update.isPending, onSave: save, onDiscard: discard}}
}
