{-# LANGUAGE DataKinds, OverloadedStrings #-}
import Persona.Questions (askHelper)
import Tidepool.Actors.Exomonad
import Tidepool.Agent.Contract (AgentSpec, NoTools(..), defaultSpec, specTools)
import Tidepool.Inspection (display)

let bare = defaultSpec { specTools = NoTools } :: AgentSpec NoTools '[]
Right checked <- validateAgentSpec bare
Right seed <- checkpoint currentModel "companion questions"
Right helper <- spawnSubagent (ForkCtx seed) SameDir (defaultValidatedSpawnOptions currentModel checked)
Right () <- releaseCheckpoint seed
saved <- askHelper helper "Which planet is closest to the Sun?"
display (either id id (snd saved))
