import {useSearchParams} from 'react-router-dom'

/** The active tab of a page, held in `?tab=`; the first of `tabs` by default. Pairs with `TabLink`. */
export function useUrlTab(tabs: readonly string[]) {
    const [params, setParams] = useSearchParams()
    const asked = params.get('tab')
    return {
        value: asked && tabs.includes(asked) ? asked : tabs[0],
        onValueChange: (tab: string) => setParams({tab}, {replace: true}),
    }
}
