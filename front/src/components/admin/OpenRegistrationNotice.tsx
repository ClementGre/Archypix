import {DoorOpen} from 'lucide-react'
import {Notice} from '@/components/common/Notice'
import {settingRowId} from '@/components/admin/settingRow'
import type {FieldMeta} from '@/lib/types'

/** Warns while anyone may register (feature 43 §5.8). Behind a resolver a backend's own mode has no effect. */
export function OpenRegistrationNotice({fields, onShow}: {
    fields: FieldMeta[] | undefined
    /** Brings the settings on screen first, when they are not. */
    onShow?: () => void
}) {
    const value = (key: string) => fields?.find((f) => f.key === key)?.value
    if (value('registration_mode') !== 'open' || value('use_resolver') === true) return null
    const show = () => {
        onShow?.()
        // The tab changes in a transition, so its settings are not there at once.
        setTimeout(() => document.getElementById(settingRowId('registration_mode'))?.scrollIntoView({block: 'center'}), onShow ? 100 : 0)
    }
    return (
        <Notice tone="warning" icon={DoorOpen}>
            Registration is open to anyone.{' '}
            <button type="button" className="underline" onClick={show}>Show the setting</button>
        </Notice>
    )
}
