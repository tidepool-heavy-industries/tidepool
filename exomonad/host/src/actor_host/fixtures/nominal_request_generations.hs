import qualified Tidepool.Agent.Contract as A
data ScopeToken = ScopeToken Int
Right twinTarget <- spawnSubagent (FreshCtx "Compare two request accessors") SameDir (defaultSpawnOptions currentModel (A.defaultWorkbenchSpec @'[Replies]))
Right twinRequest <- request @Int twinTarget (ScopeToken 41) (defaultRequestOptions { requestReporting = NotifyOwner })
