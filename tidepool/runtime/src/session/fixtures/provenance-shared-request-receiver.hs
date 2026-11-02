let sharedReceiver :: AgentProtocol () -> Eff '[Core.ActorLocal AgentProtocol, Core.AgentTools, Core.AgentSession, Core.Actor, Core.FsRead, Core.Worktree, Core.Notifications, Core.Console, Core.Sleep] ()
    sharedReceiver (RunRequest action) = action
    sharedUnitReply :: ()
    sharedUnitReply = ()
    unusedSharedRequest :: Text -> Eff '[Replies] ()
    unusedSharedRequest = Shared.emit
