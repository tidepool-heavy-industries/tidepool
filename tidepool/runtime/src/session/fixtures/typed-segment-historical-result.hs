{-# NOINLINE unreachedAwait #-}
unreachedAwait :: Reply.Request T.Text -> Watch.Await T.Text
unreachedAwait value = Watch.result value
{-# NOINLINE unreachedIntAwait #-}
unreachedIntAwait :: Reply.Request Int -> Watch.Await Int
unreachedIntAwait value = Watch.result value
segmentRecord (11 :: Int)
