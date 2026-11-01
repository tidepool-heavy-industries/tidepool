{-# LANGUAGE FlexibleContexts #-}
{-# NOINLINE historicalPoll #-}
historicalPoll :: Reply.Request Text.Text -> Eff '[Replies] (Reply.ResponseState Text.Text)
historicalPoll request = Reply.pollResponse request
{-# NOINLINE historicalPollPoly #-}
historicalPollPoly :: Member Replies effs => Reply.Request Text.Text -> Eff effs (Reply.ResponseState Text.Text)
historicalPollPoly request = Reply.pollResponse request
