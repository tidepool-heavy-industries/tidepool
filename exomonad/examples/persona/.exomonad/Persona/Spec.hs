{-# LANGUAGE DuplicateRecordFields #-}
{-# LANGUAGE DataKinds #-}
{-# LANGUAGE DeriveGeneric #-}
{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE TypeOperators #-}
module Persona.Spec (agentSpec, runtimeSpec, helperSpec, PersonaEffects, HelperEffects) where
import GHC.Generics (Generic)
import Control.Monad.Freer (Members)
import Tidepool.Aeson (FromJSON)
import Tidepool.Agent.Contract
import Tidepool.Records (FsError)
import qualified Tidepool.File as File
import qualified Persona.FileTools as Files
import qualified Tidepool.Command.Tools as CommandTools
import Tidepool.Effects.Core
  ( AskUser, Commands, Console, FsRead, FsWrite, Jev, Reflect, RuntimeInfo, Source, Web
  , Actor, ActorContext, AgentLaunch, AgentInspection
  , AgentControl, Notifications, ResourceScopes, BoundWorktree )
import Tidepool.Agent.Reply (Replies)
import Tidepool.Agent.Watch (Watches)
import qualified Persona.Orientation as Orientation

-- These base rows are delegable. Sync supplies invocation-only context editing
-- and reload; child grants retain only the effects listed here.
type PersonaEffects =
  '[AskUser, Commands, Console, FsRead, FsWrite, Jev, Reflect, RuntimeInfo, Source, Web
   , Actor, ActorContext, AgentLaunch, AgentInspection
   , AgentControl, Notifications, ResourceScopes, BoundWorktree, Replies, Watches]
-- Helpers can explore, compose and curate their own context. Findings return
-- to the companion, which owns human-facing forms and durable memory edits.
type HelperEffects =
  '[Console, FsRead, Jev, Reflect, RuntimeInfo, Source, Web
   , Actor, ActorContext, AgentLaunch, AgentInspection, AgentControl
   , Notifications, ResourceScopes, BoundWorktree, Replies, Watches]
-- Hosted functions use an object input. The operation retains typed
-- create/replace intent inside that object.
data WriteFileInput = WriteFileInput { operation :: Files.WriteInput }
  deriving (Generic)
instance FromJSON WriteFileInput
instance JsonSchema WriteFileInput

data PersonaTools effects mode = PersonaTools
  { read_file :: mode :- Sync (Call Files.ReadInput (Either Files.FileToolError Files.ReadReceipt))
  , write_file :: mode :- Sync (Call WriteFileInput (Either FsError File.CommitOutcome))
  , edit_file :: mode :- Sync (Call Files.EditInput (Either Files.FileToolError File.CommitOutcome))
  , preview_edit :: mode :- Sync (Call Files.EditInput (Either Files.FileToolError Files.PreviewReceipt))
  , shell :: CommandTools.ShellTools mode
  , haskell :: mode :- Sync (HaskellCell effects)
  , reload :: mode :- Sync (Call ReloadInput (Either ReloadError ReloadOutcome))
  }
  deriving (Generic)
-- Try adding an afterTool hook here to notice something useful after a call.
-- A hook receives completed ToolCall and ToolResult values; compile, schema and
-- other preexecution refusals do not invoke it. Annotation: Annotated
-- adds a note beside the result; NoAnnotation leaves it alone. With this spec,
-- a notebook call is the whole cell, rather than each helper invoked inside it.
-- A Jev/Reflect-using hook needs those effects in this signature's constraints.
-- Save the implementation in a module, connect it here, then reload. You can
-- add or replace the hook without adding a new registered tool.
agentSpec :: (KnownToolEffects effects, ConcurrentEffects effects, Subset effects (ContextOrderedEffects effects), Members '[Commands, FsRead, FsWrite, Console, Watches] effects)
  => AgentSpec (PersonaTools effects) effects
agentSpec = defaultSpec { specTools = PersonaTools
  { read_file = presentWith presentJson $ syncTool
      "Read a workspace file and its version. The returned file object contains its resolved absolute path; reuse that complete object unchanged for edits or replacement. Optional expectedVersion detects drift; range uses inclusive 1-based lines."
      Files.readFileTool
  , write_file = presentWith presentJson $ syncTool
      "Choose Create or Replace inside operation. For Replace, reuse the complete file object returned by read_file unchanged. Stale versions refuse publication."
      (\(WriteFileInput intent) -> Files.writeFileTool intent)
  , edit_file = presentWith presentJson $ syncTool
      "Apply sequential literal text replacements. Reuse the complete file object returned by read_file unchanged. Each oldText must occur exactly once in the result of preceding edits; stale versions refuse publication."
      Files.editFileTool
  , preview_edit = presentWith presentJson $ syncTool
      "Preview sequential literal text replacements without writing. Reuse the complete file object returned by read_file unchanged; each oldText must occur exactly once in the result of preceding edits."
      Files.previewEditTool
  , shell = CommandTools.tools
  , haskell = haskellTool "Use the persistent Haskell notebook to recall and save memory, search the web, use forms, and compose reusable functions, Jev judgments, actors and workflows. Use the installed file tools for direct source reads and edits, including when a notebook cell will not compile. Inspect active source separately from drafts; explicitly validate and reload edits before relying on them. Bind evidence before displaying selections."
  , reload = standardReload }
  , initialContext = Just Orientation.startup }

-- Optional arrival policy: retain authored memory and describe actual runtime
-- facts as observed while initialization is running.
runtimeSpec :: (KnownToolEffects effects, ConcurrentEffects effects, Subset effects (ContextOrderedEffects effects), Members '[Commands, FsRead, FsWrite, Console, RuntimeInfo, Watches] effects)
  => AgentSpec (PersonaTools effects) effects
runtimeSpec = agentSpec { initialContext = Just Orientation.startupWithRuntime }

data HelperTools effects mode = HelperTools
  { haskell :: mode :- Sync (HaskellCell effects) }
  deriving (Generic)
helperSpec :: (KnownToolEffects effects, ConcurrentEffects effects, Subset effects (ContextOrderedEffects effects))
  => AgentSpec (HelperTools effects) effects
helperSpec = defaultSpec { specTools = HelperTools
  { haskell = haskellTool "Compose an investigation in Haskell. Retain evidence, distinguish uncertainty, and return findings through the typed request. Curate your own context as useful; the companion owns durable memory edits and human-facing forms." } }
