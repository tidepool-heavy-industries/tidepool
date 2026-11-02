let sharedProducer :: Int -> Eff '[Replies] ()
    sharedProducer _ = Shared.emit "original input"
