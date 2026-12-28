import {Ticket, Users} from 'lucide-react'
import {toast} from 'sonner'
import {notify} from '@/stores/history'
import {InvitesManager} from '@/components/admin/InvitesManager'
import {useAuthStore} from '@/stores/auth'
import {apiErrorMessage} from '@/api/client'
import {useInvitations, useInviteMutations, useInvites, useRegistrationInfo} from '@/hooks/useInvites'
import {SettingsSection} from './form'

/** The user's invites + invitation graph (feature 23 §6). */
export function InvitesSettingsTab() {
    const {data: invites, isLoading} = useInvites()
    const {data: info} = useRegistrationInfo()
    const {data: graph} = useInvitations()
    const {mint, revoke} = useInviteMutations()
    const isAdmin = useAuthStore((s) => s.user?.is_admin ?? false)
    const canMint = info ? info.mode !== 'admin_invite' || isAdmin : false

    return (
        <>
            <SettingsSection icon={Ticket} title={info?.mode === 'open' ? 'Referral link' : 'Invites'}>
                <InvitesManager
                    invites={invites}
                    isLoading={isLoading}
                    mode={info?.mode}
                    canMint={canMint}
                    onMint={(body) => mint.mutateAsync({max_uses: body.max_uses, expires_in_days: body.expires_in_days})}
                    onRevoke={async (code) => {
                        try {
                            await revoke.mutateAsync(code)
                            notify('Invite revoked')
                        } catch (e) {
                            toast.error('Could not revoke', {description: apiErrorMessage(e)})
                        }
                    }}
                />
            </SettingsSection>

            {graph && (graph.invited_by || graph.invited.length > 0) && (
                <SettingsSection icon={Users} title="Invited people" className="space-y-3 text-sm">
                    {graph.invited_by && (
                        <p className="text-muted-foreground">
                            Invited by <span className="font-medium text-foreground">@{graph.invited_by}</span>
                        </p>
                    )}
                    {graph.invited.length > 0 && (
                        <div>
                            <p className="mb-1 text-muted-foreground">
                                You brought in {graph.invited.length} {graph.invited.length === 1 ? 'person' : 'people'}:
                            </p>
                            <div className="flex flex-wrap gap-1.5">
                                {graph.invited.map((u) => <span key={u} className="rounded-full bg-muted px-2 py-0.5 text-xs">@{u}</span>)}
                            </div>
                        </div>
                    )}
                </SettingsSection>
            )}
        </>
    )
}
