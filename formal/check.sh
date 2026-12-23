#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Proves the models with Tamarin and checks every verdict, including controls that must fail. Needs
# `tamarin-prover`.
#
# formal/check.sh                   every model and its controls formal/check.sh MODEL LEMMA
# one lemma, without verdict checks
set -eu
cd "$(dirname "$0")"
limit=${TAMARIN_LIMIT:-600}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failed=0

# Runs tamarin with a time limit (macOS has no `timeout`) and keeps its output.
run() { # output file, arguments... (the model file last)
    out=$1
    shift
    tamarin-prover "$@" +RTS -N8 -RTS >"$out" 2>&1 &
    pid=$!
    # The guard's output is discarded so that it holds no pipe open.
    ( sleep "$limit"; kill "$pid" 2>/dev/null ) >/dev/null 2>&1 &
    guard=$!
    wait "$pid" || true
    kill "$guard" 2>/dev/null || true
    wait "$guard" 2>/dev/null || true
}

summary() { # output file
    sed -n '/summary of summaries/,$p' "$1" | grep -E "verified|falsified|WARNING" | sed 's/ - found trace//; s/ - no trace found//' ||
        echo "  no summary: did not finish within ${limit}s"
}

expect() { # output file, lemma, verified|falsified
    line=$(sed -n '/summary of summaries/,$p' "$1" | grep -E "^ *$2 " || true)
    case "$line" in
    *"$3"*) printf '  %s: %s\n' "$2" "$3" ;;
    *)
        echo "NOT AS EXPECTED: $2 should be $3, got: ${line:-no verdict}"
        failed=1
        ;;
    esac
}

# Every lemma of the unmodified model must be proved, without warnings.
whole() { # model
    echo "== $1"
    run "$work/main" --prove "$1"
    for lemma in $(sed -n '/summary of summaries/,$p' "$work/main" | sed -nE 's/^ *([a-z_]+) \((all|exists)-traces?\).*/\1/p'); do
        expect "$work/main" "$lemma" verified
    done
    # The summary must list every lemma declared outside controls.
    declared=$(tamarin-prover --parse-only "$1" 2>/dev/null | grep -cE '^lemma ' || true)
    proved=$(sed -n '/summary of summaries/,$p' "$work/main" | grep -cE '\((all|exists)-traces?\).*verified' || true)
    if [ "$declared" -eq 0 ] || [ "$proved" -ne "$declared" ] || grep -q 'wellformedness check failed' "$work/main"; then
        echo "NOT AS EXPECTED: $1 declares $declared lemmas, $proved verified; warnings or timeouts"
        summary "$work/main"
        failed=1
    fi
}

# A control breaks a rule, and each named lemma must be falsified. No helper lemma is assumed, so a
# false one cannot hide the attack.
control() { # model, flags (space separated), lemma...
    model=$1
    flags=$2
    shift 2
    echo "== $model, control $flags: an attack must be found"
    sed -E 's/\[reuse(, use_induction)?(, heuristic=S)?\]//' "$model" >"$work/bare.spthy"
    for lemma in "$@"; do
        defines=""
        for flag in $flags; do defines="$defines -D=$flag"; done
        # shellcheck disable=SC2086 # the flags are separate words
        run "$work/control" $defines "--prove=$lemma" $mode "$work/bare.spthy"
        expect "$work/control" "$lemma" falsified
    done
}

if [ $# -eq 2 ]; then
    run "$work/one" "--prove=$2" "$1"
    summary "$work/one"
    exit 0
fi

# Media keys.
whole media_keys.spthy
# Breadth first: without helpers, depth first follows an endless chain of sends.
mode=--stop-on-trace=bfs
control media_keys.spthy ALLOW_REINSTALL a_key_and_counter_are_never_used_twice nothing_is_accepted_for_an_epoch_after_it_was_retired
mode=--stop-on-trace=dfs
control media_keys.spthy KEEP_DELIVERING a_removed_member_learns_nothing_said_from_its_removal_on

# Admission.
whole admission.spthy
control admission.spthy "NO_REQUEST_TAG NO_PSK" with_no_leak_and_no_removal_a_real_room_is_closed
control admission.spthy "NO_REQUEST_TAG" whoever_is_added_held_the_invitation a_link_that_leaks_later_opens_nothing_already_said
control admission.spthy "NO_PSK" a_joiner_is_in_a_real_room_with_its_real_policy what_is_said_stays_in_the_room
control admission.spthy "NO_JOINER_CHECK" a_joiner_is_in_a_real_room_with_its_real_policy
# Breadth first: depth first follows an endless chain of commits that admit nobody.
mode=--stop-on-trace=bfs
control admission.spthy "NO_APPROVAL" after_a_removal_nobody_is_added_without_approval whoever_is_added_held_the_invitation
mode=--stop-on-trace=dfs
control admission.spthy "NO_POSSESSION" an_admission_answers_a_request_made_for_it
control admission.spthy "NO_POLICY_BINDING" a_joiner_is_in_a_real_room_with_its_real_policy
control admission.spthy "NO_REQUEST_SEAL" who_asks_stays_unknown_to_the_server
mode=--stop-on-trace=bfs
control admission.spthy "NO_CHALLENGE" a_request_admits_once
mode=--stop-on-trace=dfs

# The delivery service.
whole delivery.spthy
control delivery.spthy "NO_SIGNATURE_CHECK" only_a_holder_of_the_epoch_moves_its_room_on
control delivery.spthy "KEY_OF_THE_LINK" a_removed_member_moves_the_room_no_further only_a_holder_of_the_epoch_gets_a_ticket only_a_holder_of_the_epoch_puts_a_member_out
control delivery.spthy "NO_TICKET_CHECK" only_a_holder_of_the_epoch_gets_a_ticket
control delivery.spthy "NO_PUT_OUT_CHECK" only_a_holder_of_the_epoch_puts_a_member_out

# The organizer of a closed room.
whole organizer.spthy
control organizer.spthy NO_WELCOME_CHECK a_newcomer_to_a_closed_link_is_in_the_organizers_group
control organizer.spthy NO_CLAIM_CHECK only_the_organizer_takes_a_free_closed_room
control organizer.spthy PROOF_ON_THE_NETWORK only_the_organizer_takes_a_free_closed_room

# What each half of the design guarantees alone. Lemmas false in a configuration are not assumed,
# and every assumed lemma is proved.
half() { # flag, lemmas whose [reuse] must go (a regular expression), lemmas to prove
    echo "== admission.spthy, $1: what the other half alone guarantees"
    sed -E "/^lemma ($2)/s/ \[reuse(, use_induction)?\]//" admission.spthy >"$work/half.spthy"
    wanted=""
    for lemma in $3; do wanted="$wanted --prove=$lemma"; done
    # shellcheck disable=SC2086 # one argument per lemma
    run "$work/half" "-D=$1" $wanted "$work/half.spthy"
    for lemma in $3; do expect "$work/half" "$lemma" verified; done
}

# Key schedule alone (no request mark): real rooms stay closed while the invitation never reaches
# the server, and no room can be made up.
half NO_REQUEST_TAG \
    'whoever_is_added|the_secret_of_a_real_epoch|a_media_key_leaves|a_link_that_leaks' \
    'members_work_with_made_invitations an_invitation_stays_secret after_a_removal_nobody_is_added_without_approval
a_newcomers_own_key_stays_with_it a_media_key_comes_from_its_epoch_or_from_one_who_left
a_joiner_is_in_a_real_room_with_its_real_policy an_epoch_belongs_to_one_invitation
without_the_mark_an_epoch_secret_still_needs_the_invitation without_the_mark_a_media_key_still_needs_the_invitation
whoever_speaks_is_in_an_epoch_that_was_made_or_accepted with_no_leak_and_no_removal_a_real_room_is_closed'

# Mark alone (no pre-shared key): no stranger is added and real rooms stay closed, even after a
# later leak; rooms can then be made up, as the control shows.
half NO_PSK \
    'a_joiner_is_in_a_real_room' \
    'members_work_with_made_invitations an_invitation_stays_secret after_a_removal_nobody_is_added_without_approval
a_newcomers_own_key_stays_with_it a_media_key_comes_from_its_epoch_or_from_one_who_left
whoever_is_added_held_the_invitation the_secret_of_a_real_epoch_stays_in_the_room
an_epoch_belongs_to_one_invitation a_media_key_leaves_the_room_only_with_a_removed_member
a_link_that_leaks_later_opens_nothing_already_said an_admission_answers_a_request_made_for_it
with_no_leak_and_no_removal_a_real_room_is_closed'

if [ "$failed" -ne 0 ]; then
    exit 1
fi
echo "every verdict as expected"
