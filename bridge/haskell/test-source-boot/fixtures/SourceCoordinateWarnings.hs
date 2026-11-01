{-# OPTIONS_GHC -Wmissing-signatures -Wtabs -fglasgow-exts #-}
module SourceCoordinateWarnings (targetWarning) where

import qualified SourceCoordinateWarningDependency

{-# LINE 71 "main/SourceCoordinateWarningDependency.hs" #-}
targetWarning	= SourceCoordinateWarningDependency.importedWarning
