import qualified Tidepool.Agent.Reply as Reply
accessed <- Reply.currentRequest @ScopeToken @Int
_ <- display (case accessed of { Reply.RequestActive _ _ -> True; _ -> False })
_ <- display (case accessed of { Reply.RequestUnavailable Reply.RequestTypeMismatch -> True; _ -> False })
