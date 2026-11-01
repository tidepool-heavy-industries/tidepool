{-# NOINLINE historicalPoll #-}
historicalPoll :: Reply.Request Text.Text -> Eff '[Replies] (Reply.ResponseState Text.Text)
historicalPoll request = Reply.pollResponse request
