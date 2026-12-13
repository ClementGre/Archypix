import {Eye, SlidersHorizontal} from 'lucide-react'
import {Button} from '@/components/ui/button'
import {Label} from '@/components/ui/label'
import {RadioGroup, RadioGroupItem} from '@/components/ui/radio-group'
import {Skeleton} from '@/components/ui/skeleton'
import {Switch} from '@/components/ui/switch'
import {ShowAllMenu} from '@/components/photos/SensitiveVeil'
import {useAdvancedUi, useSettings} from '@/hooks/useSettings'
import type {Hemisphere, SensitiveDisplayMode} from '@/lib/types'
import {useSettingsDraft} from '@/hooks/useSettingsDraft'
import {OptionRadio, SaveBar, SettingsSection} from './form'

// Feature 38 §3. A curtain against accidental viewing, not access control — the copy says so.
const SENSITIVE_OPTIONS: { value: SensitiveDisplayMode; label: string; description: string }[] = [
    {value: 'visible', label: 'Visible', description: 'Show them like any other picture, with a red marker.'},
    {value: 'blurred', label: 'Blurred', description: 'A blurred placeholder until you reveal them.'},
    {value: 'redacted', label: 'Redacted', description: 'A dark tile — not even the colours show.'},
    {value: 'hidden', label: 'Hidden', description: 'Left out of the gallery; shown redacted inside a sensitive tag.'},
]

const KEYS = ['sensitive_display_mode', 'hemisphere'] as const

export function DisplayTab() {
    const {data: settings} = useSettings()
    const {draft, set, bar} = useSettingsDraft(KEYS)
    const [advanced, setAdvanced] = useAdvancedUi()

    return (
        <>
            <SettingsSection icon={Eye} title="Pictures">
                {!draft ? <Skeleton className="h-40 w-full"/> : <>
                    <div className="space-y-3">
                        <Label>Sensitive pictures</Label>
                        <p className="text-xs text-muted-foreground">
                            Pictures under a tag marked <em>Sensitive</em>. This only changes how this app shows
                            them: they are still shared, synced over WebDAV, and downloadable.
                        </p>
                        <OptionRadio idPrefix="sensitive" options={SENSITIVE_OPTIONS} value={draft.sensitive_display_mode}
                                     onChange={(v) => set({sensitive_display_mode: v})}/>
                        {/* Tab-only and never saved (§4) — the countdown lives in the top bar. */}
                        {settings?.sensitive_display_mode !== 'visible' && (
                            <ShowAllMenu>
                                <Button variant="outline" size="sm">
                                    <Eye className="mr-1.5 h-4 w-4"/> Show them in this tab for a while…
                                </Button>
                            </ShowAllMenu>
                        )}
                    </div>

                    {/* The viewer's convention, applied to every photo wherever it was taken (feature 34 §3). */}
                    <div className="space-y-1.5">
                        <Label>Seasons</Label>
                        <RadioGroup value={draft.hemisphere} onValueChange={(v) => set({hemisphere: v as Hemisphere})}
                                    className="flex flex-wrap gap-x-6 gap-y-2">
                            {(['north', 'south'] as const).map((h) => (
                                <div key={h} className="flex items-center gap-2">
                                    <RadioGroupItem value={h} id={`hemisphere-${h}`}/>
                                    <Label htmlFor={`hemisphere-${h}`} className="font-normal">
                                        {h === 'north' ? 'Northern hemisphere' : 'Southern hemisphere'}
                                    </Label>
                                </div>
                            ))}
                        </RadioGroup>
                        <p className="text-xs text-muted-foreground">
                            Which months count as which season when photos are grouped by season.
                        </p>
                    </div>

                    <SaveBar {...bar}/>
                </>}
            </SettingsSection>

            <SettingsSection icon={SlidersHorizontal} title="Interface">
                <div className="flex items-start justify-between gap-4">
                    <div className="space-y-1">
                        <Label htmlFor="advanced-ui">Advanced mode</Label>
                        <p className="text-xs text-muted-foreground">
                            Shows the engine-level settings everywhere: what automations and smart groups apply to,
                            manual-tag pruning, smart group tuning. Off, they stay one click away under “Advanced”.
                        </p>
                    </div>
                    <Switch id="advanced-ui" checked={advanced} onCheckedChange={setAdvanced}/>
                </div>
            </SettingsSection>
        </>
    )
}
