{-# LANGUAGE OverloadedStrings #-}
{-# LANGUAGE TypeApplications #-}
import qualified Data.Text as Text
import Data.List (nub)
import Tidepool.Actors.Exomonad
import Tidepool.Agent.Contract
import Tidepool.Inspection (display)
import qualified Persona.Spec as Persona
Right fileCompanion <- do
  checked <- validateAgentSpec (Persona.agentSpec @Persona.PersonaEffects)
  case checked of
    Left failure -> error (Text.pack (show failure))
    Right approved -> do
      let receipt = validationReceipt (validatedAgentSpecReport approved)
      case receipt of
        SpecValidationReceipt names effects _ SpecProviderChecked ->
          if all (`elem` names) ["read_file", "write_file", "edit_file", "preview_edit", "haskell", "reload"]
            && length names == length (nub names)
            && "FsRead" `elem` effects && "FsWrite" `elem` effects
            && "Reload" `notElem` effects && "ContextReadWrite" `notElem` effects
          then display True
          else error ("invalid file companion surface: " <> Text.pack (show receipt))
        _ -> error ("file companion provider validation was not checked: " <> Text.pack (show receipt))
      spawnSubagent (FreshCtx "Repair the draft with the installed file tools. Complete this request with the active typed reply tool.") SameDir
        (defaultValidatedSpawnOptions currentModel approved)
