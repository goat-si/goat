// @v1/surfaces/fixture: lazy subpath for ?v1fixture CSS scoping / portal check, typed against surfaces-fixture.types.ts.
import type * as Api from "./surfaces-fixture.types.ts";
import { V1Fixture as Fixture } from "../fixture/V1Fixture.tsx";

export const V1Fixture: typeof Api.V1Fixture = Fixture;
