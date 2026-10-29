let initialState :: Int
    initialState = 41
    statefulEntry :: Int -> Eff '[ActorKernel, ActorLocal Maybe] Int
    statefulEntry state = do
      next <- send @(ActorLocal Maybe) (ActorReceiveStatefulWith 7 handler)
      pure (maybe state id next)
      where
        handler :: forall result. Maybe result -> Eff '[ActorKernel, ActorLocal Maybe] ()
        handler _ = send (ActorContinueWith 7 (Nothing :: Maybe Int))
    lifecycleMapper :: Int -> Eff '[ActorKernel, ActorLocal Maybe] ()
    lifecycleMapper _ = do
      _ <- send ActorLifecycleInputWith
      send (ActorReplyWith 0 (Just ()))
