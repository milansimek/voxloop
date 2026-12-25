import { Plugin } from '@opencode/plugin'
import { createVoxloopBridge } from './bridge.ts'

export default Plugin.define({
  id: 'voxloop',
  async setup(ctx) {
    const bridge = createVoxloopBridge(ctx)
    bridge.start()
    return async () => {
      await bridge.dispose()
    }
  },
})
