waiting <- pure (unreachedAwait (Reply.Request (Reply.RequestId 17) (Ref.internalAgentRef 17 1)))
waitingTwin <- pure (unreachedAwait (Reply.Request (Reply.RequestId 19) (Ref.internalAgentRef 17 1)))
segmentRecord (997 :: Int)
