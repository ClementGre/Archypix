import type {ReactNode} from 'react'
import {Label} from '@/components/ui/label'
import {InfoPopover} from '@/components/common/InfoPopover'
import {SETTING_HELP, type SettingHelpKey} from '@/lib/models'

/** A model settings field's title, with its (i) explanation. */
export function SettingLabel({help, children}: { help: SettingHelpKey; children: ReactNode }) {
    return (
        <div className="flex items-center gap-0.5">
            <Label className="text-xs text-muted-foreground">{children}</Label>
            <SettingInfo help={help}/>
        </div>
    )
}

export function SettingInfo({help}: { help: SettingHelpKey }) {
    return <InfoPopover>{SETTING_HELP[help]}</InfoPopover>
}
