replyPrefix <- pure (T.pack "terminal-prefix-ok")
respond replyPrefix
replySuffix <- pure (T.pack "must-not-publish")
display replySuffix
