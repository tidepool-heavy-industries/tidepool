{-# LANGUAGE FlexibleContexts #-}
{-# NOINLINE historicalPollPoly #-}
historicalPollPoly :: Member Replies effs => Reply.Request Text.Text -> Eff effs (Reply.ResponseState Text.Text)
historicalPollPoly request = Reply.pollResponse request
