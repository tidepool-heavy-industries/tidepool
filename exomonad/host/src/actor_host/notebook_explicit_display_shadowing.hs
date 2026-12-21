import qualified Tidepool.Effects.Core as Core
preview <- send (Core.DisplayWith ((0, 0, 0), "preview", [(1, "detail")], False)
  ((\_ -> do
      (identity, key, _) <- send Core.DisplayExpansionInputWith
      let detail = tshow (callbackDetail shadowed key)
      _ <- send (Core.DisplayWith (identity, detail, [], False)
        ((\_ -> pure ()) :: Int -> Eff '[Console] ()))
      pure ()) :: Int -> Eff '[Console] ()))
